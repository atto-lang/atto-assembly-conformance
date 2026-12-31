// AttoAssembly v5: turns of one actor overlap, share memory through atomics, and stay confined
// even when they race on purpose.
#include "tenant_vm_support.hpp"
#include <atomic>
#include <chrono>
#include <thread>
enum : std::uint32_t { kMeet, kMeetSerial, kCount, kRace, kLeaf, kSlots, kTrap, kLoad, kStore, kAdd, kCas };

int main() {
    TenantVmHost host;
    VmLimits limits; limits.max_parallel_turns = 4;
    const VmHandle vm = open(host, "tenant", limits), victim = open(host, "victim", limits);

    // Four turns of one actor run at once. Each keeps its own input.
    const VmActor meet = spawn(host, vm, kMeet);
    std::vector<std::future<TurnResult>> turns;
    for (std::uint32_t i = 0; i < 4; ++i) turns.push_back(host.call(meet, word(100 + i)));
    for (std::uint32_t i = 0; i < 4; ++i) CHECK(reply(turns[i].get()) == 100 + i);

    // The same program built for serial turns never meets, so the deadline ends it.
    VmLimits quick = limits; quick.turn_deadline_ms = 100;
    const VmHandle serial = open(host, "serial", quick);
    const VmActor alone = spawn(host, serial, kMeetSerial);
    auto first = host.call(alone, word(1)), second = host.call(alone, word(2));
    CHECK(first.get().failure == FailReason::TurnDeadline);
    CHECK(second.get().failure == FailReason::TurnDeadline);
    CHECK(host.stats().traps_contained == 2); // those two, and no more from here on

    // No update is lost by atomic add, compare-exchange, or a lock around plain access.
    const VmActor count = spawn(host, vm, kCount);
    turns.clear();
    for (int i = 0; i < 16; ++i) turns.push_back(host.call(count, word(2500)));
    for (auto& t : turns) CHECK(reply(t.get()) == 0);
    CHECK(reply(call(host, count, 0)) == 3u * 16u * 2500u);

    // Atomic accesses have the same edges as plain ones and must also be aligned.
    for (const std::uint32_t kind : {kLoad, kStore, kAdd, kCas}) {
        const VmActor edge = spawn(host, vm, kind);
        for (const std::uint32_t offset : {0u, 4u, 4088u, 4092u}) CHECK(reply(call(host, edge, offset)) == 0);
        for (const std::uint32_t offset : {1u, 2u, 3u, 5u, 4089u, 4090u, 4091u}) {
            const auto r = call(host, edge, offset);
            CHECK(r.status == Status::GuestError); CHECK(r.guest_code == -6);
        }
        for (const std::uint32_t offset : {4093u, 4096u, 4100u, 65536u, 0x7ffffffcu, 0x80000000u, 0xfffffffcu, 0xffffffffu}) {
            const auto r = call(host, edge, offset);
            CHECK(r.status == Status::GuestError); CHECK(r.guest_code == -3);
        }
    }

    // Racing on an offset between its check and its use gives a legal access or a trap.
    // A neighbour in another tenant counts throughout.
    std::atomic<bool> done {false};
    std::atomic<std::uint32_t> neighbour {0};
    std::thread honest([&] {
        const VmActor calm = spawn(host, victim, kCount);
        while (!done) { CHECK(reply(call(host, calm, 1)) == 0); neighbour.fetch_add(1); }
        CHECK(reply(call(host, calm, 0)) == 3u * neighbour.load());
    });
    const VmActor race = spawn(host, vm, kRace);
    int caught = 0, finished = 0;
    // How often turns really collide depends on the machine, so go on until some do.
    const auto give_up = std::chrono::steady_clock::now() + std::chrono::seconds(30);
    for (int round = 0; round < 150 || (caught == 0 && std::chrono::steady_clock::now() < give_up); ++round) {
        auto writer = host.call(race, word(0));
        std::vector<std::future<TurnResult>> readers;
        for (int i = 0; i < 3; ++i) readers.push_back(host.call(race, word(1)));
        for (auto& t : readers) {
            const auto r = t.get();
            if (r.status == Status::Ok) ++finished;
            else { CHECK(r.status == Status::GuestError); CHECK(r.guest_code == -3); ++caught; }
        }
        CHECK(reply(writer.get()) == 0);
    }
    CHECK(caught > 0); // otherwise nothing raced and this shows nothing

    // Turns that spawn, send and stop through one slot at once keep it whole.
    const VmActor slots = spawn(host, vm, kSlots);
    turns.clear();
    for (int i = 0; i < 8; ++i) turns.push_back(host.call(slots, word(200)));
    for (auto& t : turns) CHECK(reply(t.get()) == 0);

    // A trap ends one turn. The turn beside it finishes and the actor does not restart.
    const VmActor trap = spawn(host, vm, kTrap);
    auto waits = host.call(trap, word(0)), fails = host.call(trap, word(1));
    const auto failed = fails.get();
    CHECK(failed.status == Status::GuestError); CHECK(failed.guest_code == -1);
    CHECK(reply(waits.get()) == 5);

    done = true;
    honest.join();
    CHECK(neighbour > 0);
    CHECK(host.snapshot(vm).actor_restarts == 0);
    CHECK(host.snapshot(vm).phase == Phase::Running);
    CHECK(host.stats().wild_accesses == 0);
    CHECK(host.stats().traps_contained == 2);
    std::printf("PASS: v5 overlapping turns; %d races trapped and %d finished beside %u neighbour turns\n",
        caught, finished, neighbour.load());
}
