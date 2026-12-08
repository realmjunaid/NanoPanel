//! Container runtime interface. Containers are postponed (PLAN.md section 24);
//! this trait is kept so a Podman or Docker backend can be added later
//! without touching the rest of the panel. No implementation is shipped.

/// A container runtime that can run one Compose project per site.
pub trait ContainerRuntime {
    /// Short name shown in the UI, such as "podman".
    fn name(&self) -> &'static str;
    /// Whether the runtime binary is installed on this server.
    fn is_installed(&self) -> bool;
}
