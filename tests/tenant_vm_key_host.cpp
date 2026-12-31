// A tenant's library runs only under the key of that tenant's own programs.
// Arguments: library, key of its programs, key of other programs, both as hex.
#define ATTO_NO_LINKED_GUEST // this host loads its guest
#include "oreslang/runtime/TenantVmGuestLoader.hpp"
#include "tenant_vm_support.hpp"
#include <fstream>
#include <iterator>
#include <string>

static GuestArtifactKey key(const char* hex) {
    GuestArtifactKey out{};
    CHECK(std::strlen(hex) == 64);
    for (std::size_t i = 0; i < 32; ++i) out[i] = static_cast<std::uint8_t>(std::stoi(std::string(hex + 2 * i, 2), nullptr, 16));
    return out;
}

int main(int argc, char** argv) {
    CHECK(argc == 4);
    std::ifstream in(argv[1], std::ios::binary);
    const std::string bytes{std::istreambuf_iterator<char>(in), {}};
    const std::string digest = sha256_hex(bytes.data(), bytes.size());

    // The digest is right, so only the key can tell that this is another tenant's library.
    const auto swapped = load_guest_library_with_key(argv[1], digest, key(argv[3]));
    CHECK(swapped.module == nullptr);

    const auto guest = load_guest_library_with_key(argv[1], digest, key(argv[2]));
    if (!guest.module) { std::printf("FAIL: %s\n", guest.error.c_str()); return 1; }
    TenantVmHost host;
    VmSpec spec; spec.tenant_id = "tenant"; spec.module = guest.module; spec.module_owner = guest.owner;
    const auto vm = host.open(spec);
    CHECK(vm.status == Status::Ok);
    CHECK(reply(call(host, spawn(host, vm.handle, 0), 41)) == 42);
    std::puts("PASS: ran under its own key, refused under another");
}
