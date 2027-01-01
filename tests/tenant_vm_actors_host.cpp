// Runs every program of the guest as one actor and prints what each turn gives.
// Arguments: a digit for each program, the bytes of its messages, and then the inputs, in order.
#include "tenant_vm_support.hpp"

int main(int argc, char** argv) {
    TenantVmHost host;
    for (std::uint32_t kind = 0; kind < ores_vm_guest_module.kind_count; ++kind) {
        // A tenant per program keeps one program's fate from touching the next.
        VmLimits limits;
        limits.restart_budget = 1000000;
        limits.restart_backoff_ms = 0;
        const VmHandle vm = open(host, ("t" + std::to_string(kind)).c_str(), limits);
        const VmActor actor = spawn(host, vm, kind);
        const std::size_t bytes = static_cast<std::size_t>(argv[1][kind] - '0');
        for (int i = 2; i < argc; ++i) {
            const long long input = std::strtoll(argv[i], nullptr, 10); // little endian, so the low bytes come first
            std::vector<std::uint8_t> message(bytes);
            std::memcpy(message.data(), &input, bytes);
            const auto r = host.call(actor, message).get();
            if (r.status == Status::ActorRestarted) {
                CHECK(r.failure == FailReason::Trap);
                std::printf("%u restarted\n", kind);
                continue;
            }
            CHECK(r.status == Status::Ok);
            std::int32_t narrow = 0;
            long long wide = 0;
            if (r.payload.size() == 4) { std::memcpy(&narrow, r.payload.data(), 4); wide = narrow; }
            else { CHECK(r.payload.size() == 8); std::memcpy(&wide, r.payload.data(), 8); }
            std::printf("%u ok%zu %lld\n", kind, r.payload.size(), wide);
        }
        host.kill(vm);
    }
}
