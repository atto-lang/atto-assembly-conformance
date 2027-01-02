// Runs every v9 program of the guest as one actor and prints what each turn gives.
// Arguments: for each program whether its messages have a tail (0 or 1), and whether its start arguments do (-1 without a start
// step), separated by a comma, then "--", and then the words and lengths of the messages, in order. The first is for the start
// step. Byte n of a tail is 7 n plus the word.
#include "tenant_vm_support.hpp"

static std::vector<std::uint8_t> message(long long word, std::size_t length, bool tail, bool start) {
    std::vector<std::uint8_t> b(16 + (tail ? length : 0));
    const std::uint64_t shape = 1 | std::uint64_t{start} << 16 | std::uint64_t{tail} << 17;
    std::memcpy(b.data(), &shape, 8);
    std::memcpy(b.data() + 8, &word, 8);
    for (std::size_t n = 16; n < b.size(); ++n) b[n] = static_cast<std::uint8_t>(7 * (n - 16) + static_cast<unsigned long long>(word));
    return b;
}

static void print(std::uint32_t kind, const TurnResult& r) {
    std::printf("%u ", kind);
    if (r.status == Status::ActorRestarted) { CHECK(r.failure == FailReason::Trap); std::puts("restarted"); return; }
    // The host itself refuses mail that is longer than half the area of a turn.
    if (r.status == Status::PayloadTooLarge) { std::puts("refused"); return; }
    if (r.status == Status::GuestError) { CHECK(r.guest_code == -4); std::puts("refused"); return; }
    CHECK(r.status == Status::Ok);
    for (std::uint8_t byte : r.payload) std::printf("%02x", byte);
    std::puts(".");
}

int main(int argc, char** argv) {
    TenantVmHost host;
    const int kinds = static_cast<int>(ores_vm_guest_module.kind_count);
    CHECK(std::string(argv[kinds + 1]) == "--");
    for (int kind = 0; kind < kinds; ++kind) {
        int tail = 0, arguments = 0;
        CHECK(std::sscanf(argv[kind + 1], "%d,%d", &tail, &arguments) == 2);
        VmLimits limits;
        limits.restart_budget = 1000000;
        limits.restart_backoff_ms = 0;
        const VmHandle vm = open(host, ("t" + std::to_string(kind)).c_str(), limits);
        const VmActor actor = spawn(host, vm, static_cast<std::uint32_t>(kind));
        bool starting = arguments >= 0;
        for (int i = kinds + 2; i < argc; ++i) {
            long long word = 0; unsigned long length = 0;
            CHECK(std::sscanf(argv[i], "%lld,%lu", &word, &length) == 2);
            const TurnResult r = host.call(actor, message(word, length, starting ? arguments == 1 : tail == 1, starting)).get();
            print(static_cast<std::uint32_t>(kind), r);
            // Arguments that are refused leave an actor that was not started.
            if (r.status != Status::GuestError && r.status != Status::PayloadTooLarge) starting = false;
        }
        host.kill(vm);
    }
}
