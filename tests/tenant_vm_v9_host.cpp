// AttoAssembly v9: the memory of a turn, and tails of messages, start arguments, replies and state.
// Argument: "plain", or "fault" for guests whose turns fail in the middle of a commit if the first word is 77.
#include "tenant_vm_support.hpp"
#include <chrono>
#include <future>
#include <thread>
enum : std::uint32_t { kStore, kRelay, kChild, kWide, kLongReply, kTaker };
enum : std::int64_t { kPut, kGet, kAppend, kPutAndFail, kPutTwice, kFault = 77 };
enum : std::int64_t { kForward, kStart, kTell, kStartAndFail };

using Words = std::vector<std::uint64_t>;
/// The bytes of a message. Words whose bit in `actors` is set are references.
static std::vector<std::uint8_t> bytes(const Words& words, const std::string* tail, std::uint32_t actors = 0, bool start = false) {
    std::vector<std::uint8_t> b(8 + 8 * words.size());
    const std::uint64_t shape = words.size() | std::uint64_t{start} << 16 | std::uint64_t{tail != nullptr} << 17 | std::uint64_t{actors} << 32;
    std::memcpy(b.data(), &shape, 8);
    if (!words.empty()) std::memcpy(b.data() + 8, words.data(), 8 * words.size());
    if (tail) b.insert(b.end(), tail->begin(), tail->end());
    return b;
}
struct Reply { Words words; std::string tail; };
static Reply take(const TurnResult& r, std::size_t words) {
    CHECK(r.status == Status::Ok); CHECK(r.payload.size() >= 8 * words);
    Reply out{Words(words), std::string(r.payload.begin() + static_cast<std::ptrdiff_t>(8 * words), r.payload.end())};
    if (words) std::memcpy(out.words.data(), r.payload.data(), 8 * words);
    return out;
}
static void refused(const TurnResult& r) { CHECK(r.status == Status::GuestError); CHECK(r.guest_code == -4); }
static void failed(const TurnResult& r) { CHECK(r.status == Status::ActorRestarted); CHECK(r.failure == FailReason::Trap); }
static VmLimits many_restarts() {
    VmLimits l; l.restart_budget = 1000000; l.restart_backoff_ms = 0; l.max_payload_bytes = l.max_reply_bytes = 1 << 20; return l;
}
static std::string text(std::size_t length, unsigned seed) {
    std::string s(length, '\0');
    for (std::size_t n = 0; n < length; ++n) s[n] = static_cast<char>(seed + n * 31 + n / 251);
    return s;
}

struct Tenant {
    TenantVmHost& host;
    VmHandle vm;
    Tenant(TenantVmHost& h, const char* id, VmLimits limits = many_restarts()) : host(h), vm(open(h, id, limits)) {}
    VmActor make(std::uint32_t kind) { return spawn(host, vm, kind); }
    TurnResult raw(const VmActor& to, const std::vector<std::uint8_t>& b) { return host.call(to, b).get(); }
    TurnResult send(const VmActor& to, std::int64_t command, const std::string& tail) { return raw(to, bytes({std::uint64_t(command)}, &tail)); }
    /// The store then has this many changes and this tail.
    void holds(const TurnResult& r, std::uint64_t count, const std::string& tail) {
        const Reply reply = take(r, 1);
        CHECK(reply.words[0] == count); CHECK(reply.tail == tail);
    }
    std::uint64_t relay(const VmActor& to, std::int64_t command, const VmActor& with, const std::string& tail) {
        return take(raw(to, bytes({std::uint64_t(command), with.guest_ref()}, &tail, 2)), 1).words[0];
    }
    std::size_t settle() {
        const auto give_up = std::chrono::steady_clock::now() + std::chrono::seconds(20);
        for (;;) {
            const auto s = host.snapshot(vm);
            CHECK(s.status == Status::Ok);
            if (!s.inflight && !s.running) return s.live_actors;
            CHECK(std::chrono::steady_clock::now() < give_up);
            std::this_thread::sleep_for(std::chrono::milliseconds(1));
        }
    }
};

static void state_has_a_tail(TenantVmHost& host) {
    Tenant t(host, "state");
    const VmActor store = t.make(kStore), other = t.make(kStore);
    t.holds(t.send(store, kGet, ""), 0, "");
    std::uint64_t count = 0;
    for (std::size_t length : {1u, 7u, 8u, 9u, 0u, 63u, 64u, 65u, 4095u, 4096u, 65535u, 65536u, 3u}) {
        t.holds(t.send(store, kPut, text(length, 1)), ++count, text(length, 1));
        // Turns that change nothing and turns that fail leave it as it was, whichever of the two places has it.
        t.holds(t.send(store, kGet, text(100, 9)), count, text(length, 1));
        for (int i = 0; i < 3; ++i) failed(t.send(store, kPutAndFail, text(65536, 2)));
        t.holds(t.send(store, kGet, ""), count, text(length, 1));
    }
    // The second change of a turn counts. This one is half of the first.
    t.holds(t.send(store, kPutTwice, "abcdef"), ++count, "abc");
    std::string whole = "abc";
    for (std::size_t length : {5u, 0u, 1000u, 64000u}) {
        whole += text(length, 3);
        t.holds(t.send(store, kAppend, text(length, 3)), ++count, whole);
    }
    // More than the state may have, and more than a message may have.
    failed(t.send(store, kAppend, text(2000, 4)));
    failed(t.send(store, kPut, text(65537, 4)));
    CHECK(t.send(store, kPut, text(262144 + 129, 4)).status == Status::GuestError);
    t.holds(t.send(store, kGet, ""), count, whole);
    t.holds(t.send(other, kGet, ""), 0, "");
    // A message that says nothing of a tail, arguments, and one that is too short.
    refused(t.raw(store, bytes({kGet}, nullptr)));
    const std::string some = "some";
    refused(t.raw(store, bytes({kGet}, &some, 0, true)));
    refused(t.raw(store, bytes({kGet, 1}, &some)));
    refused(t.raw(store, bytes({}, &some)));
    for (std::size_t length : {0u, 1u, 7u, 8u, 15u}) refused(t.raw(store, std::vector<std::uint8_t>(length)));
    // A tail for a module that takes none.
    refused(t.raw(t.make(kTaker), bytes({8}, &some)));
}

static void actors_send_tails(TenantVmHost& host) {
    Tenant t(host, "send");
    const VmActor relay = t.make(kRelay), store = t.make(kStore);
    std::uint64_t count = 0;
    for (std::size_t length : {0u, 1u, 8u, 1000u, 65536u}) {
        CHECK(t.relay(relay, kForward, store, text(length, 5)) == 1);
        t.settle();
        t.holds(t.send(store, kGet, ""), ++count, text(length, 5));
    }
    // A child is started with at most 64 bytes, and sends them on. One that cannot be started leaves nothing behind.
    CHECK(t.relay(relay, kTell, store, "nobody") == 0);
    const std::size_t before = t.settle();
    CHECK(t.relay(relay, kStart, store, text(65, 6)) == 0);
    CHECK(t.settle() == before);
    CHECK(t.relay(relay, kStart, store, text(64, 6)) == 1);
    CHECK(t.settle() == before + 1);
    t.holds(t.send(store, kGet, ""), ++count, text(64, 6));
    CHECK(t.relay(relay, kTell, store, "more") == 1);
    // A turn that fails takes back the child and both tails.
    const std::string tail = "lost";
    failed(t.raw(relay, bytes({kStartAndFail, store.guest_ref()}, &tail, 2)));
    CHECK(t.settle() == before + 1);
    t.holds(t.send(store, kGet, ""), count, text(64, 6));
}

static void a_start_step_has_a_tail(TenantVmHost& host) {
    Tenant t(host, "start");
    const VmActor store = t.make(kStore), child = t.make(kChild);
    const Words arguments{5, store.guest_ref()};
    const std::string first = text(64, 7), large = text(65, 7);
    refused(t.send(child, 1, "x"));
    refused(t.raw(child, bytes(arguments, nullptr, 2, true)));
    refused(t.raw(child, bytes(arguments, &large, 2, true)));
    refused(t.raw(child, bytes(arguments, &first, 2)));
    CHECK(take(t.raw(child, bytes(arguments, &first, 2, true)), 0).tail.empty());
    Reply r = take(t.send(child, 1, "ab"), 2);
    CHECK((r.words == Words{1, 5})); CHECK(r.tail == first + "ab");
    // After a restart the step gets the same arguments again, and the state is that of the last commit.
    for (std::uint64_t starts = 2; starts < 6; ++starts) {
        failed(t.send(child, -1, "lost"));
        r = take(t.send(child, 1, "c"), 2);
        CHECK((r.words == Words{starts, 5})); CHECK(r.tail == first + "ab" + std::string(starts - 1, 'c'));
    }
    t.settle();
    t.holds(t.send(store, kGet, ""), 5, first);
    // The state has room for 128 bytes. The step runs before the message that fails.
    failed(t.send(child, 1, text(100, 1)));
    CHECK((take(t.send(child, 1, ""), 2).words == Words{6, 5}));
}

static void limits_end_a_turn(TenantVmHost& host) {
    Tenant t(host, "limits");
    const VmActor taker = t.make(kTaker);
    // The turn has 8 bytes in use when it starts to take. It gave them back.
    const auto takes = [&](std::int64_t size) { return t.raw(taker, bytes({std::uint64_t(size)}, nullptr)); };
    for (std::int64_t size : {0, 1, 8, 4088, 4089, 4096}) {
        CHECK((take(takes(size), 2).words == Words{0, std::uint64_t((size + 7) / 8 * 8)}));
    }
    for (std::int64_t size : {std::int64_t{4097}, std::int64_t{-1}, std::int64_t{-8}, INT64_MIN, INT64_MAX, INT64_MAX - 7, std::int64_t{1} << 32}) failed(takes(size));

    VmLimits small = many_restarts(); small.max_reply_bytes = 1000; small.max_payload_bytes = 1000;
    Tenant s(host, "small", small);
    const VmActor replies = s.make(kLongReply);
    for (std::uint64_t length : {0u, 1u, 991u, 992u}) {
        const Reply r = take(s.raw(replies, bytes({length}, nullptr)), 1);
        CHECK(r.tail == std::string(length, '\0')); CHECK(r.words[0] == (length + 7) / 8 * 8);
    }
    for (std::uint64_t length : {993u, 65536u}) failed(s.raw(replies, bytes({length}, nullptr)));
    // The host takes no more mail than the tenant may send. The turn that tried goes on.
    const VmActor relay = s.make(kRelay), store = s.make(kStore);
    CHECK(s.relay(relay, kForward, store, text(976, 1)) == 1);
    CHECK(s.send(store, kPut, text(985, 1)).status == Status::PayloadTooLarge);
    s.settle();
    s.holds(s.send(store, kGet, ""), 1, text(976, 1));
}

/// Each of 1,600 turns fills a MiB with its own number while others do the same, in the same actor and in another tenant.
static void turns_share_no_memory(TenantVmHost& host) {
    Tenant a(host, "wide-a"), b(host, "wide-b");
    const VmActor actors[] = {a.make(kWide), a.make(kWide), b.make(kWide)};
    std::vector<std::thread> senders;
    for (std::uint64_t sender = 0; sender < 8; ++sender) senders.emplace_back([&, sender] {
        for (std::uint64_t n = 0; n < 200; ++n) {
            const std::uint64_t number = (sender << 32 | n) * 0x0001000100010001ull + 1;
            const TurnResult r = host.call(actors[(sender + n) % 3], bytes({number}, nullptr)).get();
            CHECK(take(r, 1).words[0] == number);
        }
    });
    for (auto& s : senders) s.join();
}

int main(int argc, char** argv) {
    const std::string mode = argc > 1 ? argv[1] : "plain";
    TenantVmHost host;
    if (mode == "plain") {
        state_has_a_tail(host);
        actors_send_tails(host);
        a_start_step_has_a_tail(host);
        limits_end_a_turn(host);
        turns_share_no_memory(host);
        std::puts("PASS: v9 tails went through messages, starts, replies and state, and no turn saw the memory of another");
        return 0;
    }
    // A fault in the middle of a commit leaves the words and the tail from before.
    Tenant t(host, "fault");
    const VmActor store = t.make(kStore);
    std::uint64_t count = 0;
    for (unsigned round = 0; round < 4; ++round) {
        t.holds(t.send(store, kPut, text(1000 + round, round)), ++count, text(1000 + round, round));
        for (int i = 0; i < 3; ++i) failed(t.send(store, kFault, text(65536, 9)));
        t.holds(t.send(store, kGet, ""), count, text(1000 + round, round));
    }
    std::puts("PASS: a fault in the middle of a v9 commit left the words and the tail from before");
}
