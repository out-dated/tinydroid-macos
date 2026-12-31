//! What macOS says about the computer (crate::real): container check via known markers, virtual machines via sysctl and CPUID,
//! and the parts on the PCI bus via `sysctl kern.hv_vmm_present`/`hw.model` (no Linux /sys). The Mac must be a real computer, not a VM.
use std::path::Path;

extern "C" {
    fn sysctlbyname(name: *const std::ffi::c_char, oldp: *mut std::ffi::c_void, oldlenp: *mut usize, newp: *mut std::ffi::c_void, newlen: usize) -> std::ffi::c_int;
}

fn sysctl_str(name: &std::ffi::CStr) -> Option<String> {
    let mut b = [0u8; 512];
    let mut n = b.len();
    let r = unsafe { sysctlbyname(name.as_ptr(), b.as_mut_ptr() as *mut _, &mut n, std::ptr::null_mut(), 0) };
    if r != 0 { return None; }
    Some(String::from_utf8_lossy(&b[..n.saturating_sub(1).min(b.len())]).to_string())
}

fn sysctl_u64(name: &std::ffi::CStr) -> Option<u64> {
    let mut v: u64 = 0;
    let mut n = std::mem::size_of::<u64>();
    let r = unsafe { sysctlbyname(name.as_ptr(), &mut v as *mut _ as *mut _, &mut n, std::ptr::null_mut(), 0) };
    if r != 0 { return None; }
    Some(v)
}

/// Is this program kept apart from the rest of the computer, in a container? macOS has no containers in the Linux sense,
/// but sandboxed builds may expose markers. Check the same common markers If present.
pub fn apart() -> Option<String> {
    for f in ["/.dockerenv", "/run/.containerenv", "/run/systemd/container"].iter() {
        if Path::new(f).exists() { return Some(format!("container, {f}")); }
    }
    None
}

/// Does one of these stand on the case of the computer? macOS does not expose chassis asset tags; use model identifiers matched by the caller.
pub fn case(names: &[&str]) -> bool {
    let model = sysctl_str(c"hw.model").unwrap_or_default();
    names.iter().any(|n| model.starts_with(n))
}

/// What does the processor say? macOS runs on Intel Macs and on VMs (Parallels/VMware/Hyper-V on Intel, QEMU/KVM, Apple's VirtualApple on ARM).
/// The CPUID hypervisor bit and "thermometer" check from real.rs is the same logic: we use it with the macOS CPU, and kern.hv_vmm_present as a second signal.
pub fn guest() -> Option<String> {
    let cpu = crate::real::played(|l| { let r = std::arch::x86_64::__cpuid(l); [r.eax, r.ebx, r.ecx, r.edx] }, false);
    if cpu.is_some() { return cpu; }
    if sysctl_u64(c"kern.hv_vmm_present").unwrap_or(0) != 0 { return Some("virtual machine (kern.hv_vmm_present)".into()); }
    let model = sysctl_str(c"hw.model").unwrap_or_default();
    if model.starts_with("Virtual") || model.contains("VMware") || model.contains("Parallels") { return Some(format!("virtual machine ({model})")); }
    None
}

/// The parts that are on the bus (macOS has no /sys/bus/pci): use CPUID/processor info only, so this returns none. The VM check above covers sysctl/CPUID hypervisors.
pub fn parts() -> Vec<[u16; 4]> { vec![] }

#[cfg(test)]
mod tests {
    #[test]
    fn real_mac_has_a_cpu() { assert!(std::arch::is_x86_feature_detected!("sse4.2") || cfg!(not(target_arch = "x86_64"))); }
}
