// Runs every v8 program of the guest as one actor and prints what each turn gives.
// Arguments: for each program the words of its messages and of its start arguments (-1 without a start step), separated by a
// comma, then "--", and then the inputs, in order. Word n of a message is the input plus n. The first input is for the start step.
#include "tenant_vm_support.hpp"

static std::vector<std::uint8_t> message(long long input, int words, bool start) {
    std::vector<std::uint8_t> b(8 + 8 * static_cast<std::size_t>(words));
    const std::uint64_t shape = static_cast<std::uint64_t>(words) | std::uint64_t{start} << 16;
    std::memcpy(b.data(), &shape, 8);
    for (int n = 0; n < words; ++n) {
        const std::uint64_t word = static_cast<std::uint64_t>(input) + static_cast<std::uint64_t>(n);
        std::memcpy(b.data() + 8 + 8 * n, &word, 8);
    }
    return b;
}

static void print(std::uint32_t kind, const TurnResult& r) {
    if (r.status == Status::ActorRestarted) {
        CHECK(r.failure == FailReason::Trap);
        std::printf("%u restarted\n", kind);
        return;
    }
    CHECK(r.status == Status::Ok); CHECK(r.payload.size() % 8 == 0);
    std::printf("%u ok", kind);
    for (std::size_t at = 0; at < r.payload.size(); at += 8) {
        long long word; std::memcpy(&word, r.payload.data() + at, 8);
        std::printf(" %lld", word);
    }
    std::puts("");
}

int main(int argc, char** argv) {
    TenantVmHost host;
    const int kinds = static_cast<int>(ores_vm_guest_module.kind_count);
    CHECK(std::string(argv[kinds + 1]) == "--");
    for (int kind = 0; kind < kinds; ++kind) {
        int words = 0, arguments = 0;
        CHECK(std::sscanf(argv[kind + 1], "%d,%d", &words, &arguments) == 2);
        VmLimits limits;
        limits.restart_budget = 1000000;
        limits.restart_backoff_ms = 0;
        const VmHandle vm = open(host, ("t" + std::to_string(kind)).c_str(), limits);
        const VmActor actor = spawn(host, vm, static_cast<std::uint32_t>(kind));
        for (int i = kinds + 2; i < argc; ++i) {
            const bool start = i == kinds + 2 && arguments >= 0;
            print(static_cast<std::uint32_t>(kind), host.call(actor, message(std::strtoll(argv[i], nullptr, 10), start ? arguments : words, start)).get());
        }
        host.kill(vm);
    }
}
