// AttoAssembly v6: an actor can send to itself and stop itself, and reaches nobody else that way.
#include "tenant_vm_support.hpp"
#include <chrono>
#include <thread>
enum : std::uint32_t { kCountdown, kQuits, kWild };

int main() {
    TenantVmHost host;
    const VmHandle vm = open(host, "tenant");
    const VmActor busy = spawn(host, vm, kCountdown), idle = spawn(host, vm, kCountdown);
    CHECK(reply(call(host, busy, 50)) == 0);
    const auto give_up = std::chrono::steady_clock::now() + std::chrono::seconds(20);
    while (reply(call(host, busy, 0)) != 50 && std::chrono::steady_clock::now() < give_up) std::this_thread::yield();
    // 50 turns and no more, and none of them in the other actor.
    std::this_thread::sleep_for(std::chrono::milliseconds(50));
    CHECK(reply(call(host, busy, 0)) == 50);
    CHECK(reply(call(host, idle, 0)) == 0);

    const VmActor quits = spawn(host, vm, kQuits), stays = spawn(host, vm, kQuits);
    CHECK(reply(call(host, quits, 0)) == 1);
    CHECK(call(host, quits, 0).status != Status::Ok);
    CHECK(reply(call(host, stays, 0)) == 1); // stopping one did not stop the other

    const VmActor wild = spawn(host, vm, kWild);
    for (const std::uint32_t slot : {0u, 15u}) CHECK(reply(call(host, wild, slot)) == 0);
    for (const std::uint32_t slot : {16u, 17u, 0x80000000u, 0xffffffffu}) {
        const auto r = call(host, wild, slot);
        CHECK(r.status == Status::GuestError); CHECK(r.guest_code == -7);
    }
    std::puts("PASS: v6 actors sent to themselves and stopped themselves, and only themselves");
}
