//! A scripted OPC UA server for tests and drills.
//!
//! Scenario files under testdata/scenarios describe tags and how their values
//! move, so a drill gets the same value changes every run and can predict how
//! many rows should land in the historian.

pub mod scenario;
pub mod server;
