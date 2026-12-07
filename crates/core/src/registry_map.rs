use crate::optimizer::Optimizer;
use crate::optimizers::cpu::{AffinityOptimizer, EcoQosOptimizer, PriorityOptimizer};
use crate::optimizers::gpu::{GpuPreferenceOptimizer, NvidiaOptimizer};
use crate::optimizers::ram::WorkingSetTrimmer;
use crate::optimizers::system::{PowerPlanOptimizer, RegistryTweakOptimizer, TimerResolutionOptimizer};

/// Returns all available optimizers in the canonical order: cpu → gpu → ram → system.
///
/// Order:
/// 1. cpu_priority
/// 2. cpu_ecoqos
/// 3. cpu_affinity
/// 4. gpu_preference
/// 5. nvidia_lock_clocks
/// 6. ram_trim
/// 7. power_plan
/// 8. timer_resolution
/// 9. registry_tweaks
pub fn all_optimizers() -> Vec<Box<dyn Optimizer>> {
    vec![
        Box::new(PriorityOptimizer),
        Box::new(EcoQosOptimizer),
        Box::new(AffinityOptimizer),
        Box::new(GpuPreferenceOptimizer),
        Box::new(NvidiaOptimizer::new()),
        Box::new(WorkingSetTrimmer),
        Box::new(PowerPlanOptimizer),
        Box::new(TimerResolutionOptimizer),
        Box::new(RegistryTweakOptimizer),
    ]
}
