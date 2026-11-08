//! `AAudio` result codes as the shared supervisor's [`StreamError`]s; the supervisor itself
//! (`Backoff`, `Event`, `supervise`) is [`wolf_host::reopen`].

pub use wolf_host::reopen::*;

/// The `AAUDIO_ERROR_*` result codes of `AAudio`, which this module reads without the NDK's
/// headers (the same values, `aaudio_result_t`).
mod code {
    pub const DISCONNECTED: i32 = -899;
    pub const ILLEGAL_ARGUMENT: i32 = -898;
    pub const INTERNAL: i32 = -896;
    pub const INVALID_STATE: i32 = -895;
    pub const INVALID_HANDLE: i32 = -892;
    pub const UNIMPLEMENTED: i32 = -890;
    pub const UNAVAILABLE: i32 = -889;
    pub const NO_FREE_HANDLES: i32 = -888;
    pub const NO_MEMORY: i32 = -887;
    pub const NULL: i32 = -886;
    pub const TIMEOUT: i32 = -885;
    pub const WOULD_BLOCK: i32 = -884;
    pub const INVALID_FORMAT: i32 = -883;
    pub const OUT_OF_RANGE: i32 = -882;
    pub const NO_SERVICE: i32 = -881;
    pub const INVALID_RATE: i32 = -880;
}

/// The error an `AAudio` result code (`AAUDIO_ERROR_*`) reports.
///
/// A sample rate the device does not take is not a refusal: the stream is opened at the rate of
/// the device it is opened on, and a new device has a rate of its own (earbuds that negotiated
/// another rate than the speaker's are such a case), so the next stream is tried.
pub fn stream_error_from_aaudio(result: i32) -> StreamError {
    match result {
        code::DISCONNECTED => StreamError::Disconnected,
        code::NO_SERVICE => StreamError::ServiceDied,
        code::INVALID_HANDLE | code::INVALID_STATE => StreamError::Closed,
        code::INTERNAL | code::UNAVAILABLE | code::TIMEOUT | code::INVALID_RATE => {
            StreamError::Broken
        }
        code::ILLEGAL_ARGUMENT
        | code::UNIMPLEMENTED
        | code::NO_FREE_HANDLES
        | code::NO_MEMORY
        | code::NULL
        | code::WOULD_BLOCK
        | code::INVALID_FORMAT
        | code::OUT_OF_RANGE => StreamError::Refused,
        // `AAUDIO_ERROR_BASE` and the codes a newer Android adds: not known to be refusals, so a
        // new stream is tried (the tries run out, see `RETRY_DELAYS`).
        _ => StreamError::Broken,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn invalid_rate_error_is_retryable_not_refused() {
        // The rate of a device is its own: a refused one is no reason to stop trying.
        assert_eq!(
            stream_error_from_aaudio(code::INVALID_RATE),
            StreamError::Broken
        );
        assert!(stream_error_from_aaudio(code::INVALID_RATE).reopens());
        for (result, error) in [
            (code::DISCONNECTED, StreamError::Disconnected),
            (code::NO_SERVICE, StreamError::ServiceDied),
            (code::INVALID_HANDLE, StreamError::Closed),
            (code::INVALID_STATE, StreamError::Closed),
            (code::INTERNAL, StreamError::Broken),
            (code::UNAVAILABLE, StreamError::Broken),
            (code::TIMEOUT, StreamError::Broken),
            (code::ILLEGAL_ARGUMENT, StreamError::Refused),
            (code::INVALID_FORMAT, StreamError::Refused),
            (code::OUT_OF_RANGE, StreamError::Refused),
            // `AAUDIO_ERROR_BASE`, and a code of a newer Android.
            (-900, StreamError::Broken),
            (-1, StreamError::Broken),
        ] {
            assert_eq!(stream_error_from_aaudio(result), error, "{result}");
        }
    }
}
