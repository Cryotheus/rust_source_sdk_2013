//! Resolution in retail TF2's 64-bit Windows `server.dll`, which has no
//! signature for `CParticleSystemMgr::RecreateDictionary` yet.

/// Always `None`: no signature finds `RecreateDictionary` yet.
///
/// # Safety
///
/// The module containing `address` stays loaded throughout this call.
pub(super) unsafe fn resolve(_address: usize) -> Option<usize> {
	None
}
