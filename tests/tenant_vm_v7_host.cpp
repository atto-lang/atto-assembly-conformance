// AttoAssembly v7: a turn that fails leaves no trace, and an actor keeps its state when it restarts.
// Argument: "plain", or "fault" and "unsafe" for guests whose turns fail in the middle of a commit on 77.
#include "tenant_vm_support.hpp"
#include <chrono>
#include <thread>
enum : std::uint32_t { kLeaf, kDriver, kTorn, kParallel, kSender };
enum : std::uint32_t { kSpawn, kSpawnAndFail, kSend, kStopAndFail, kStop, kCount, kCountAndFail,
    kTellSelf, kTellSelfAndFail, kCountAndSpin, kFault = 77 };

static std::vector<std::uint8_t> wide(std::int64_t v) { std::vector<std::uint8_t> b(8); std::memcpy(b.data(), &v, 8); return b; }
static std::int64_t wide(const TurnResult& r) {
    CHECK(r.status == Status::Ok); CHECK(r.payload.size() == 8);
    std::int64_t v; std::memcpy(&v, r.payload.data(), 8); return v;
}
static void refused(const TurnResult& r, std::int64_t code) { CHECK(r.status == Status::GuestError); CHECK(r.guest_code == code); }
static void failed(const TurnResult& r) { CHECK(r.status == Status::ActorRestarted); CHECK(r.failure == FailReason::Trap); }
static VmLimits many_restarts() { VmLimits l; l.restart_budget = 1000000; l.restart_backoff_ms = 0; return l; }

/// Waits until nothing runs or waits, and gives the number of actors.
static std::size_t actors(TenantVmHost& host, const VmHandle& vm) {
    const auto give_up = std::chrono::steady_clock::now() + std::chrono::seconds(20);
    for (;;) {
        const auto s = host.snapshot(vm);
        CHECK(s.status == Status::Ok);
        if (!s.inflight && !s.running) return s.live_actors;
        CHECK(std::chrono::steady_clock::now() < give_up);
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }
}

static void undoes_what_a_failed_turn_did(TenantVmHost& host) {
    VmLimits limits = many_restarts(); limits.turn_deadline_ms = 200;
    const VmHandle vm = open(host, "undo", limits);
    const VmActor driver = spawn(host, vm, kDriver);
    const auto ask = [&](std::uint32_t command) { return call(host, driver, command); };
    // State.
    CHECK(reply(ask(kCount)) == 1);
    failed(ask(kCountAndFail));
    CHECK(reply(ask(kCount)) == 2);
    // An actor it started, and the slot with its reference.
    CHECK(actors(host, vm) == 1);
    failed(ask(kSpawnAndFail));
    CHECK(actors(host, vm) == 1);
    CHECK(reply(ask(kSend)) == 0);
    CHECK(reply(ask(kSpawn)) == 1);
    CHECK(actors(host, vm) == 2);
    CHECK(reply(ask(kSend)) == 1);
    failed(ask(kSpawnAndFail)); // into the slot in use
    CHECK(actors(host, vm) == 2);
    CHECK(reply(ask(kSend)) == 1);
    // A stop.
    failed(ask(kStopAndFail));
    CHECK(actors(host, vm) == 2);
    CHECK(reply(ask(kSend)) == 1);
    // A message, here one to itself that would count.
    CHECK(reply(ask(kTellSelf)) == 1);
    CHECK(actors(host, vm) == 2);
    CHECK(reply(ask(kCount)) == 4);
    failed(ask(kTellSelfAndFail));
    CHECK(actors(host, vm) == 2);
    CHECK(reply(ask(kCount)) == 5);
    // The same for a turn that the host has to end, which restarts the actor. The slots survive that too.
    const auto spun = ask(kCountAndSpin);
    CHECK(spun.status == Status::ActorRestarted); CHECK(spun.failure == FailReason::TurnDeadline);
    CHECK(reply(ask(kCount)) == 6);
    CHECK(reply(ask(kSend)) == 1);
    CHECK(reply(ask(kStop)) == 1);
    CHECK(actors(host, vm) == 1);
    CHECK(reply(ask(kSend)) == 0);

    // Turns that overlap keep nothing, but what they started is undone as well.
    const VmActor parallel = spawn(host, vm, kParallel);
    CHECK(reply(call(host, parallel, 0)) == 1);
    CHECK(actors(host, vm) == 3);
    for (int i = 0; i < 5; ++i) failed(call(host, parallel, 1));
    CHECK(actors(host, vm) == 3);

    // An actor that only sends has slots too, and its state lies behind them.
    CHECK(ores_vm_guest_module.kinds[kSender].instance_bytes == 16 * 8);
    const VmActor sender = spawn(host, vm, kSender);
    for (std::int64_t slot = 0; slot < 16; ++slot) CHECK(wide(host.call(sender, wide(slot)).get()) == slot);
    failed(host.call(sender, wide(16)).get());
    CHECK(wide(host.call(sender, wide(0)).get()) == 16);

    // Messages of another length than the type.
    const VmActor leaf = spawn(host, vm, kLeaf);
    refused(call(host, leaf, 1), -4);
    refused(host.call(leaf, {}).get(), -4);
    refused(host.call(driver, wide(0)).get(), -4);
    CHECK(wide(host.call(leaf, wide(INT64_MAX)).get()) == INT64_MAX);
    failed(host.call(leaf, wide(1)).get());
    CHECK(wide(host.call(leaf, wide(-1)).get()) == INT64_MAX - 1);

    // An actor that fails again and again ends, and its tenant goes on.
    const VmHandle strict = open(host, "strict");
    const VmActor crashes = spawn(host, strict, kDriver), calm = spawn(host, strict, kDriver);
    for (int i = 0; i < 3; ++i) failed(call(host, crashes, kCountAndFail));
    CHECK(call(host, crashes, kCountAndFail).status == Status::ActorTerminated);
    CHECK(reply(call(host, calm, kCount)) == 1);
}

int main(int argc, char** argv) {
    const std::string mode = argc > 1 ? argv[1] : "plain";
    TenantVmHost host;
    if (mode == "plain") {
        undoes_what_a_failed_turn_did(host);
        std::puts("PASS: a failed v7 turn left no state, messages, actors or stops behind");
        return 0;
    }
    const VmHandle vm = open(host, "fault", many_restarts());
    // Each turn checks that its four words agree, and then gives all of them the message.
    const VmActor torn = spawn(host, vm, kTorn);
    const auto set = [&](std::int64_t v) { return host.call(torn, wide(v)).get(); };
    CHECK(wide(set(5)) == 0);
    CHECK(wide(set(6)) == 5);
    const auto fault = set(kFault);
    CHECK(fault.status == Status::ActorRestarted); CHECK(fault.failure == FailReason::Trap);
    const auto after = set(7);
    if (mode == "unsafe") {
        failed(after); // half of the words are 77
        std::puts("PASS: a commit over the copy in use is noticed");
        return 0;
    }
    CHECK(wide(after) == 6);
    CHECK(wide(set(8)) == 7);
    // Two faults in a row, and what the turn wanted to start.
    const VmActor driver = spawn(host, vm, kDriver);
    CHECK(reply(call(host, driver, kSpawn)) == 1);
    CHECK(reply(call(host, driver, kCount)) == 1);
    const std::size_t before = actors(host, vm);
    for (int i = 0; i < 2; ++i) CHECK(call(host, driver, kFault).status == Status::ActorRestarted);
    CHECK(actors(host, vm) == before);
    CHECK(reply(call(host, driver, kCount)) == 2);
    CHECK(reply(call(host, driver, kSend)) == 1);
    std::puts("PASS: a fault in the middle of a commit left the state from before");
}
