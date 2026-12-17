//! One `wgpu::Instance` per process.
//!
//! Every offscreen renderer used to create its own instance.  On Vulkan, each
//! instance makes the loader scan, load, and `dlclose` driver libraries during
//! adapter enumeration; when that overlaps another thread already rendering
//! through a loader trampoline (for example debug labels in debug builds), the
//! process can crash with SIGSEGV inside `libvulkan.so`.  This was reproduced on
//! the Ubuntu 26.04 / Mesa 26.2 lavapipe CI runner: 39 of 300 parallel
//! `opencad-render` test runs crashed, none when run serially.
//!
//! Sharing a single instance keeps the loader's driver set loaded for the life of
//! the process.  Adapters and devices are still created per renderer, so no
//! rendering state is shared; the instance itself is immutable after creation
//! and `wgpu::Instance` is `Send + Sync`.

use std::sync::OnceLock;

/// The process-wide wgpu instance used for headless rendering.
///
/// Invariant: initialised exactly once (by `OnceLock`) with all backends and is
/// never mutated afterwards, so it is not global mutable state.
pub(crate) fn shared_instance() -> &'static wgpu::Instance {
    static INSTANCE: OnceLock<wgpu::Instance> = OnceLock::new();
    INSTANCE.get_or_init(|| {
        wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..Default::default()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::shared_instance;

    #[test]
    fn every_caller_gets_the_same_instance() {
        let first = shared_instance() as *const wgpu::Instance;
        let handles: Vec<_> = (0..4)
            .map(|_| std::thread::spawn(|| shared_instance() as *const wgpu::Instance as usize))
            .collect();
        for handle in handles {
            assert_eq!(handle.join().expect("thread"), first as usize);
        }
    }
}
