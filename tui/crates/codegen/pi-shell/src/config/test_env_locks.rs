//! Locks of the tests that set the `GROK_*` variables the config resolvers read.
//!
//! `std::env` is process-wide. The tests in `config/tests.rs` take one of these locks around each
//! variable they set. The `#[serial]` tests in `agent/config_tests.rs` use a different lock (the
//! `serial_test` key), so the two groups did not keep each other out. A `serial` test that removed
//! `GROK_SUBAGENTS` could run while a config test had set it to `1`, and the config test failed
//! (1 run in 10 with shuffled test order and 32 test threads). A `serial` test that needs these
//! variables clear now holds [`RuntimeEnvLocks`] for the whole test.




