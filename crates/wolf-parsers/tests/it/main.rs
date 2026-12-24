//! The integration tests of `wolf-parsers`, linked as one test binary: one link per file cost minutes
//! and gigabytes on a shared machine. Run one file with `just t wolf-parsers -E 'test(<file>::)'`.

mod archive_key_config_test;
mod archive_refusal_test;
/// The frozen reference-game data the tests read (`tools/freeze_fixtures.py`).
#[path = "../../../../test_support/fixtures.rs"]
mod fixtures;
mod fixtures_helper_test;
mod fixtures_test;
mod native_save_test;
mod official_samples_test;
mod player_only_surface_test;
mod protection_test;
mod v200_format_test;
mod v224_format_test;
mod v300_utf8_format_test;
