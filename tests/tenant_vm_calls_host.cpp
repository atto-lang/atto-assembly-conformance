// Runs every program of the guest as one actor and prints what each turn gives.
// Arguments: the inputs, in order.
#include "tenant_vm_support.hpp"

int main(int argc, char** argv) {
    TenantVmHost host;
    for (std::uint32_t kind = 0; kind < ores_vm_guest_module.kind_count; ++kind) {
        // A tenant per program keeps one program's fate from touching the next.
        const VmHandle vm = open(host, ("t" + std::to_string(kind)).c_str());
        const VmActor actor = spawn(host, vm, kind);
        for (int i = 1; i < argc; ++i) {
            const auto r = call(host, actor, static_cast<std::uint32_t>(std::strtol(argv[i], nullptr, 10)));
            if (r.status == Status::GuestError) std::printf("%u trap %lld\n", kind, static_cast<long long>(r.guest_code));
            else std::printf("%u ok %d\n", kind, static_cast<std::int32_t>(reply(r)));
        }
        host.kill(vm);
    }
}
