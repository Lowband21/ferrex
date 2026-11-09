//! Pure presentation controllers shared by the Ferrex desktop and mobile hosts.
//!
//! The crate performs no I/O and reads no clock, thread, randomness or global
//! state; `scripts/check-presentation-purity.sh` enforces that boundary.
