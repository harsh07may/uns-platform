//! Alarms: what is wrong now, what was, and who has to be told.
//!
//! This service follows the modelled tree and the health of the other
//! services, compares them with the rules in Postgres, and stores what it
//! finds before it acknowledges the message that showed it. It is a service of
//! its own so that nothing about an alarm can hold up history.
//!
//! [`rule`] judges one value. [`watch`] knows all of them and decides what
//! begins, ends and is announced. [`store`] has the tables.

pub mod broker;
pub mod rule;
pub mod store;
pub mod watch;
