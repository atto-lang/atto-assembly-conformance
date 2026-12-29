use tenant_vm::{Vm, DomainId, VmError};
use vm_policy::TenantPolicy;

extern "C" { fn atto_entry_checked(out: *mut u32) -> i32; }

// Private, statically linked test fixture only. No caller-supplied code.
fn invoke(vm: &mut Vm, domain: DomainId) -> Result<(i32,u32),VmError> {
    vm.reserve_memory(domain,256)?;
    let mut out = 0;
    // SAFETY: build.rs links one trusted checked artifact. The exclusive
    // aligned output lives until the synchronous entry returns.
    let status = unsafe { atto_entry_checked(&mut out) };
    vm.release_memory(domain,256)?;
    Ok((status,out))
}

fn main() {
    let mut vm = Vm::new();
    let policy = TenantPolicy { max_memory_bytes:256, ..Default::default() };
    let a = vm.create_tenant(policy);
    let b = vm.create_tenant(policy);
    assert_ne!(a,b);
    assert_eq!(invoke(&mut vm,a).unwrap(),(0,42));
    vm.reserve_memory(a,1).unwrap();
    assert!(matches!(invoke(&mut vm,a),Err(VmError::Memory(_))));
    assert_eq!(invoke(&mut vm,b).unwrap(),(0,42));
    assert_eq!(vm.retire_tenant(a).unwrap().released_reserved_bytes,1);
    assert!(invoke(&mut vm,a).is_err());
    assert_eq!(invoke(&mut vm,b).unwrap(),(0,42));
    assert_eq!(vm.retire_tenant(b).unwrap().released_reserved_bytes,0);
    println!("PASS: one linked entry, two domains, quota denial and retirement");
}
