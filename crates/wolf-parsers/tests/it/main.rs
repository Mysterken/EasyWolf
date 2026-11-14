//! The integration tests of `wolf-parsers`, linked as one test binary: one link per file cost minutes
//! and gigabytes on a shared machine. Run one file with `just t wolf-parsers -E 'test(<file>::)'`.

mod archive_key_config_test;
mod archive_source_test;
mod corpus_verification_test;
mod dxa_v6_test;
/// The frozen reference-game data the tests read (`tools/freeze_fixtures.py`).
#[path = "../../../../test_support/fixtures.rs"]
mod fixtures;
mod fixtures_helper_test;
mod fixtures_test;
mod legacy_v8_test;
mod native_save_test;
mod player_only_surface_test;
mod protection_test;
mod v200_archive_test;
mod v200_format_test;
mod v224_format_test;
mod v300_utf8_format_test;
mod v350_archive_test;
