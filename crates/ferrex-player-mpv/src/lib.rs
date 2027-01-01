//! Embedded libmpv bindings for Ferrex desktop playback.
//!
//! The default build has no native libmpv dependency. Enable the `linked`
//! feature only in environments that provide the selected shared library. The
//! safe owner is built over a small function table so lifecycle and failure
//! behavior remain testable without a display or libmpv installation.

#![forbid(unsafe_op_in_unsafe_fn)]

/// Raw function-table compatibility checks and libmpv handle ownership.
pub mod ffi;
mod frame;
mod node;
mod owner;
#[cfg(feature = "packet-output")]
pub mod packet;
mod raw;
#[cfg(feature = "vulkan-render")]
pub mod render;
#[cfg(feature = "vulkan-render")]
mod render_owner;
mod session;
#[cfg(all(feature = "webos", target_os = "linux"))]
pub mod webos;

pub use ffi::{
    BINDINGS_CLIENT_API, MINIMUM_CLIENT_API, MpvClientApiVersion,
    MpvCompatibilityReport, MpvFfiError, MpvFunctionTable, MpvHandle,
};
pub use frame::{
    MAX_FRAME_SOURCE_BYTES, MpvFrame, MpvFrameColor, MpvFrameReply,
    MpvFrameRequest,
};
pub use node::{MpvFormat, MpvNode, MpvNodeError, MpvNodeLimits};
pub use owner::{
    MpvShutdownReport, MpvWorker, MpvWorkerConfig, MpvWorkerError,
};
#[cfg(feature = "vulkan-render")]
pub use render_owner::{
    MpvVulkanRenderClient, MpvVulkanRenderOwner, MpvVulkanRenderStartup,
    MpvVulkanRenderWorkerConfig, MpvVulkanRenderWorkerError,
};
pub use session::{
    MpvAsyncReply, MpvConfigPolicy, MpvEndFile, MpvEndFileReason, MpvError,
    MpvEvent, MpvHook, MpvHookId, MpvHookRegistrationId, MpvLogLevel,
    MpvLogMessage, MpvMessageLevel, MpvObservationId, MpvOption,
    MpvPropertyChange, MpvRequestId, MpvRequestKind, MpvSession,
    MpvSessionConfig, MpvSessionError, MpvWakeupSignal,
};
