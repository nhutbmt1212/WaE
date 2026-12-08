use crate::optimizer::Optimizer;
use crate::optimizers::cpu::{AffinityOptimizer, EcoQosOptimizer, PriorityOptimizer};
use crate::optimizers::cpu_bg::{CpuEcoqosBgOptimizer, CpuPriorityBgOptimizer};
use crate::optimizers::gpu::{GpuPreferenceOptimizer, NvidiaOptimizer};
use crate::optimizers::ram::WorkingSetTrimmer;
use crate::optimizers::ram_deep::{MemCompressOptimizer, StandbyListOptimizer};
use crate::optimizers::system::{PowerPlanOptimizer, RegistryTweakOptimizer, TimerResolutionOptimizer};
use crate::optimizers::gaming_os::{GameDVROptimizer, MMCSSOptimizer, PowerThrottlingOptimizer, GameModeOptimizer, NotificationsOptimizer};
use crate::optimizers::services::ServicesOptimizer;
use crate::optimizers::suspend::SuspendBgOptimizer;
use crate::optimizers::parking::CoreParkingOptimizer;

/// Returns all available optimizers in the canonical order: cpu → gpu → ram → system.
///
/// Order (21 total):
/// CPU (6): cpu_priority, cpu_ecoqos, cpu_affinity, cpu_core_parking, cpu_priority_bg, cpu_ecoqos_bg
/// GPU (2): gpu_preference, nvidia_lock_clocks
/// RAM (4): ram_trim, ram_standby, ram_memcompress
/// System (9): power_plan, timer_resolution, registry_tweaks, sys_gamedvr, sys_mmcss, sys_power_throttling, sys_gamemode, sys_notifications, sys_services, sys_suspend_bg
pub fn all_optimizers() -> Vec<Box<dyn Optimizer>> {
    vec![
        // CPU optimizers
        Box::new(PriorityOptimizer),                // cpu_priority
        Box::new(EcoQosOptimizer),                  // cpu_ecoqos
        Box::new(AffinityOptimizer),                // cpu_affinity
        Box::new(CoreParkingOptimizer),             // cpu_core_parking
        Box::new(CpuPriorityBgOptimizer),           // cpu_priority_bg
        Box::new(CpuEcoqosBgOptimizer),             // cpu_ecoqos_bg
        // GPU optimizers
        Box::new(GpuPreferenceOptimizer),           // gpu_preference
        Box::new(NvidiaOptimizer::new()),           // nvidia_lock_clocks
        // RAM optimizers
        Box::new(WorkingSetTrimmer),                // ram_trim
        Box::new(StandbyListOptimizer),             // ram_standby
        Box::new(MemCompressOptimizer::default()),  // ram_memcompress
        // System optimizers
        Box::new(PowerPlanOptimizer),               // power_plan
        Box::new(TimerResolutionOptimizer),         // timer_resolution
        Box::new(RegistryTweakOptimizer),           // registry_tweaks
        Box::new(GameDVROptimizer::new()),          // sys_gamedvr
        Box::new(MMCSSOptimizer::new()),            // sys_mmcss
        Box::new(PowerThrottlingOptimizer::new()),  // sys_power_throttling
        Box::new(GameModeOptimizer::new()),         // sys_gamemode
        Box::new(NotificationsOptimizer::new()),    // sys_notifications
        Box::new(ServicesOptimizer),                // sys_services
        Box::new(SuspendBgOptimizer),               // sys_suspend_bg
    ]
}
