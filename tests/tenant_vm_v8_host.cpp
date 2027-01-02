// AttoAssembly v8: messages of several words, references in them, and a start step.
// Argument: "plain", or "fault" for guests whose turns fail in the middle of a commit if the first word is 77.
#include "tenant_vm_support.hpp"
#include <chrono>
#include <thread>
enum : std::uint32_t { kLog, kCell, kDriver, kReverse, kParallel, kForger, kEmpty, kOpener };
enum : std::int64_t { kSpawnCell, kAdd, kShare, kTake, kFail, kSpin };
constexpr std::int64_t kFault = 77;

using Words = std::vector<std::uint64_t>;
/// The bytes of a message whose words in `actors` are references. `start` marks the arguments of a start step.
static std::vector<std::uint8_t> bytes(const Words& words, std::uint32_t actors = 0, bool start = false) {
    std::vector<std::uint8_t> b(8 + 8 * words.size());
    const std::uint64_t shape = words.size() | std::uint64_t{start} << 16 | std::uint64_t{actors} << 32;
    std::memcpy(b.data(), &shape, 8);
    if (!words.empty()) std::memcpy(b.data() + 8, words.data(), 8 * words.size());
    return b;
}
static Words reply_words(const TurnResult& r) {
    CHECK(r.status == Status::Ok); CHECK(r.payload.size() % 8 == 0);
    Words w(r.payload.size() / 8);
    if (!w.empty()) std::memcpy(w.data(), r.payload.data(), r.payload.size());
    return w;
}
static void refused(const TurnResult& r) { CHECK(r.status == Status::GuestError); CHECK(r.guest_code == -4); }
static void failed(const TurnResult& r) { CHECK(r.status == Status::ActorRestarted); CHECK(r.failure == FailReason::Trap); }
static VmLimits many_restarts() { VmLimits l; l.restart_budget = 1000000; l.restart_backoff_ms = 0; return l; }

static std::size_t settle(TenantVmHost& host, const VmHandle& vm) {
    const auto give_up = std::chrono::steady_clock::now() + std::chrono::seconds(20);
    for (;;) {
        const auto s = host.snapshot(vm);
        CHECK(s.status == Status::Ok);
        if (!s.inflight && !s.running) return s.live_actors;
        CHECK(std::chrono::steady_clock::now() < give_up);
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }
}

struct Tenant {
    TenantVmHost& host;
    VmHandle vm;
    VmActor log;
    Tenant(TenantVmHost& h, const char* id, VmLimits limits) : host(h), vm(open(h, id, limits)), log(spawn(h, vm, kLog)) {}
    TurnResult send(const VmActor& to, const Words& words, std::uint32_t actors = 0, bool start = false) {
        return host.call(to, bytes(words, actors, start)).get();
    }
    /// The last total that a cell reported, how many there were, and their sum.
    Words logged() { settle(host, vm); return reply_words(send(log, {std::uint64_t(INT64_MIN)})); }
    TurnResult drive(const VmActor& to, std::int64_t command, std::int64_t value, const VmActor& with) {
        return send(to, {std::uint64_t(command), std::uint64_t(value), with.guest_ref()}, 4);
    }
    std::uint64_t did(const TurnResult& r) { const Words w = reply_words(r); CHECK(w.size() == 1); return w[0]; }
};

static void words_and_references(TenantVmHost& host) {
    VmLimits limits = many_restarts(); limits.turn_deadline_ms = 200;
    Tenant t(host, "words", limits);
    // Sixteen words there and back.
    Words sixteen;
    for (std::uint64_t n = 0; n < 16; ++n) sixteen.push_back(n * 0x0123456789abcdefull);
    const Words back(sixteen.rbegin(), sixteen.rend());
    for (std::uint32_t kind : {kReverse, kParallel}) CHECK(reply_words(t.send(spawn(host, t.vm, kind), sixteen)) == back);
    // No words at all.
    CHECK(reply_words(t.send(spawn(host, t.vm, kEmpty), {})).empty());

    // A driver starts a cell with a number and a reference that came in a message.
    const VmActor one = spawn(host, t.vm, kDriver), two = spawn(host, t.vm, kDriver);
    CHECK(t.did(t.drive(one, kSpawnCell, 100, t.log)) == 1);
    CHECK((t.logged() == Words{100, 1, 100})); // its start step reports too
    CHECK(t.did(t.drive(one, kAdd, 5, t.log)) == 1);
    CHECK((t.logged() == Words{105, 2, 205}));
    // It gives the reference of that cell to the other driver, which sends to the same cell.
    CHECK(t.did(t.drive(two, kAdd, 1, t.log)) == 0); // its slot is empty
    CHECK(t.did(t.drive(one, kShare, 0, two)) == 1);
    settle(host, t.vm);
    CHECK(t.did(t.drive(two, kAdd, 20, t.log)) == 1);
    CHECK((t.logged() == Words{125, 3, 330}));
    // A turn that fails takes back the cell that it started, with its arguments and its message.
    const auto before = settle(host, t.vm);
    failed(t.drive(one, kFail, 1000, t.log));
    CHECK(settle(host, t.vm) == before);
    CHECK((t.logged() == Words{125, 3, 330}));
    CHECK(t.did(t.drive(one, kAdd, 1, t.log)) == 1);
    CHECK((t.logged() == Words{126, 4, 456}));
}

/// The tenant's mail may have 16 bytes, and what a cell is started with has 24.
static void a_start_that_is_refused(TenantVmHost& host) {
    VmLimits limits = many_restarts(); limits.max_payload_bytes = 16;
    Tenant t(host, "refused", limits);
    const VmActor opener = spawn(host, t.vm, kOpener);
    const auto before = settle(host, t.vm);
    for (int i = 0; i < 3; ++i) CHECK(t.did(t.send(opener, {})) == 0);
    CHECK(settle(host, t.vm) == before); // no cell is left that nobody could start
    Tenant wide(host, "wide", many_restarts());
    CHECK(wide.did(wide.send(spawn(host, wide.vm, kOpener), {})) == 1);
}

static void a_start_step(TenantVmHost& host) {
    VmLimits limits = many_restarts(); limits.turn_deadline_ms = 200;
    Tenant t(host, "start", limits);
    const VmActor cell = spawn(host, t.vm, kCell);
    const Words arguments{7, t.log.guest_ref()};
    // Nothing else starts it: no message, nor arguments of another shape.
    refused(t.send(cell, {1}));
    refused(t.send(cell, arguments, 2));
    refused(t.send(cell, {7, 8}, 0, true));
    refused(t.send(cell, {7}, 0, true));
    refused(host.call(cell, {}).get());
    refused(host.call(cell, {1}).get());
    CHECK((t.logged() == Words{0, 0, 0}));
    CHECK(reply_words(t.send(cell, arguments, 2, true)).empty());
    CHECK((t.logged() == Words{7, 1, 7}));
    // Its total, how often the start step succeeded, and how often that was the first time.
    CHECK((reply_words(t.send(cell, {3})) == Words{10, 1, 1}));
    CHECK((reply_words(t.send(cell, {1})) == Words{11, 1, 1}));
    // Arguments are no message, and it starts once.
    refused(t.send(cell, arguments, 2, true));
    refused(t.send(cell, {1, 2}));
    CHECK((reply_words(t.send(cell, {1})) == Words{12, 1, 1}));
    // After a restart the step runs again, with the arguments from before, and keeps the total. It comes before the message.
    failed(t.send(cell, {std::uint64_t(-1)}));
    CHECK((reply_words(t.send(cell, {1})) == Words{13, 2, 1}));
    CHECK((reply_words(t.send(cell, {1})) == Words{14, 2, 1}));
    // It counts even if the message fails.
    failed(t.send(cell, {std::uint64_t(-1)}));
    failed(t.send(cell, {std::uint64_t(-1)}));
    CHECK((reply_words(t.send(cell, {0})) == Words{14, 4, 1}));
    // The reference among its arguments still works: each step and each message reported.
    const Words log = t.logged();
    CHECK(log[0] == 14);
    CHECK(log[1] == 10);

    // A start step that fails runs again with its arguments. Nothing that it did remains.
    const VmActor bad = spawn(host, t.vm, kCell);
    failed(t.send(bad, {std::uint64_t(-1), t.log.guest_ref()}, 2, true));
    failed(t.send(bad, {1}));
    failed(t.send(bad, {1}));
    CHECK(t.logged() == log);
    // The same in a tenant that gives up after a while. Its other actors go on.
    Tenant strict(host, "strict", VmLimits{});
    const VmActor calm = spawn(host, strict.vm, kCell), hopeless = spawn(host, strict.vm, kCell);
    CHECK(reply_words(strict.send(calm, {1, strict.log.guest_ref()}, 2, true)).empty());
    failed(strict.send(hopeless, {std::uint64_t(-1), strict.log.guest_ref()}, 2, true));
    for (int i = 0; i < 2; ++i) failed(strict.send(hopeless, {1}));
    CHECK(strict.send(hopeless, {1}).status == Status::ActorTerminated);
    CHECK((reply_words(strict.send(calm, {1})) == Words{2, 1, 1}));
}

static void nothing_is_taken_for_a_reference(TenantVmHost& host) {
    Tenant t(host, "forge", many_restarts()), other(host, "other", many_restarts());
    const VmActor driver = spawn(host, t.vm, kDriver), forger = spawn(host, t.vm, kForger);
    // The same words, but as numbers: the driver takes none of them.
    refused(t.send(driver, {std::uint64_t(kSpawnCell), 1, t.log.guest_ref()}));
    for (std::uint32_t actors : {1u, 2u, 3u, 5u, 6u, 7u, 8u, 12u, 0x10000u}) refused(t.send(driver, {std::uint64_t(kSpawnCell), 1, t.log.guest_ref()}, actors));
    // A module sends such a message itself. It names the log and is accepted, but the driver refuses it.
    const Words forged{driver.guest_ref(), t.log.guest_ref()};
    CHECK((reply_words(t.send(forger, forged, 1)) == Words{1}));
    CHECK((t.logged() == Words{0, 0, 0}));
    CHECK(t.did(t.drive(driver, kAdd, 1, t.log)) == 0);
    // A reference means nothing in another tenant, whoever it names there.
    CHECK(other.did(other.drive(spawn(host, other.vm, kDriver), kSpawnCell, 50, t.log)) == 1);
    CHECK((t.logged() == Words{0, 0, 0}));
}

int main(int argc, char** argv) {
    const std::string mode = argc > 1 ? argv[1] : "plain";
    TenantVmHost host;
    if (mode == "plain") {
        words_and_references(host);
        a_start_step(host);
        a_start_that_is_refused(host);
        nothing_is_taken_for_a_reference(host);
        std::puts("PASS: v8 messages carried words and references, and start steps ran again after a restart");
        return 0;
    }
    // A fault in the middle of a commit leaves the state from before, and no message.
    Tenant t(host, "fault", many_restarts());
    const VmActor cell = spawn(host, t.vm, kCell);
    CHECK(reply_words(t.send(cell, {1, t.log.guest_ref()}, 2, true)).empty());
    CHECK((reply_words(t.send(cell, {1})) == Words{2, 1, 1}));
    for (int i = 0; i < 3; ++i) failed(t.send(cell, {kFault}));
    CHECK((reply_words(t.send(cell, {1})) == Words{3, 4, 1}));
    CHECK(t.logged()[1] == 6);
    // The same while the start step commits. Its arguments were kept before, so it is tried again.
    const VmActor never = spawn(host, t.vm, kCell);
    failed(t.send(never, {kFault, t.log.guest_ref()}, 2, true));
    for (int i = 0; i < 3; ++i) failed(t.send(never, {1}));
    CHECK(t.logged()[1] == 6);
    std::puts("PASS: a fault in the middle of a v8 commit left the state from before");
}
