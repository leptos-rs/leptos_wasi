//! Request body collection shared by the streaming-capable adapters.
//!
//! WASI Preview 3 and the Cloudflare Workers adapter both receive their
//! request body as an [`http_body::Body`] implementation, so the
//! size-limited, deadline-aware collection logic lives here once. Transport
//! errors are handed back boxed: each adapter knows which host error type
//! to downcast for, and the policy rejections this module produces are
//! already host-neutral.

use super::policy::{
    HandlerConfig, RequestPolicyError, validate_content_length,
};
use bytes::Bytes;
use http::Request;
use http_body_util::{BodyExt, Limited};

/// The result of reading a request body under the configured policy.
#[derive(Debug)]
pub(super) enum Ingested {
    /// The body was read in full within the configured limits.
    Collected {
        /// Request head, preserved exactly as received.
        parts: http::request::Parts,
        /// The complete request body.
        body: Bytes,
    },
    /// The body breached the configured policy before or during reading.
    Rejected {
        /// Request head, preserved exactly as received.
        parts: http::request::Parts,
        /// Which configured limit the body breached.
        policy: RequestPolicyError,
    },
}

/// Reads a request body under `config`, bounded in size by the configured
/// maximum and in time by `expiry`.
///
/// `select` prefers the collect side when both are ready.
///
/// # Errors
///
/// Returns the body stream's own error when reading fails for a reason
/// other than the configured limits. Size and time breaches are policy
/// rejections, not errors.
pub(super) async fn ingest<B, Exp>(
    request: Request<B>,
    config: HandlerConfig,
    expiry: Option<Exp>,
) -> Result<Ingested, Box<dyn std::error::Error + Send + Sync>>
where
    B: http_body::Body,
    B::Data: bytes::Buf,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>> + 'static,
    Exp: std::future::Future<Output = ()>,
{
    let (parts, body) = request.into_parts();
    if let Err(policy) =
        validate_content_length(&parts.headers, config.max_request_body_size())
    {
        return Ok(Ingested::Rejected { parts, policy });
    }

    let body = Limited::new(body, config.max_request_body_size());
    let collected = match expiry {
        None => body.collect().await,
        Some(expiry) => {
            let collect = std::pin::pin!(body.collect());
            let expiry = std::pin::pin!(expiry);
            match futures::future::select(collect, expiry).await {
                futures::future::Either::Left((collected, _)) => collected,
                futures::future::Either::Right(((), _)) => {
                    let nanoseconds =
                        config.request_body_timeout_ns().unwrap_or(0);
                    return Ok(Ingested::Rejected {
                        parts,
                        policy: RequestPolicyError::BodyReadTimeout {
                            nanoseconds,
                        },
                    });
                }
            }
        }
    };

    match collected {
        Ok(body) => Ok(Ingested::Collected {
            parts,
            body: body.to_bytes(),
        }),
        Err(error) if error.is::<http_body_util::LengthLimitError>() => {
            Ok(Ingested::Rejected {
                parts,
                policy: RequestPolicyError::BodyTooLarge {
                    limit: config.max_request_body_size(),
                },
            })
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::{Ingested, ingest};
    use crate::handler::policy::{HandlerConfig, RequestPolicyError};
    use bytes::Bytes;
    use futures::executor::block_on;
    use http::{Request, header::CONTENT_LENGTH};
    use http_body::{Body, Frame};
    use http_body_util::Full;
    use std::{
        convert::Infallible,
        pin::Pin,
        task::{Context, Poll},
    };

    struct PendingBody;

    impl Body for PendingBody {
        type Data = Bytes;
        type Error = Infallible;

        fn poll_frame(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
            Poll::Pending
        }
    }

    struct FailBody;

    impl Body for FailBody {
        type Data = Bytes;
        type Error = std::io::Error;

        fn poll_frame(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
            Poll::Ready(Some(Err(std::io::Error::other("stream failure"))))
        }
    }

    #[test]
    fn content_length_over_the_limit_is_rejected_before_collect() {
        let request = Request::builder()
            .header(CONTENT_LENGTH, "9")
            .body(Full::new(Bytes::new()))
            .expect("request");
        let config = HandlerConfig::default().with_max_request_body_size(8);

        let ingested =
            block_on(ingest(request, config, None::<std::future::Ready<()>>))
                .expect("policy is Ok");

        assert!(matches!(
            ingested,
            Ingested::Rejected {
                policy: RequestPolicyError::BodyTooLarge { limit: 8 },
                ..
            }
        ));
    }

    #[test]
    fn conflicting_content_length_is_rejected() {
        let request = Request::builder()
            .header(CONTENT_LENGTH, "1")
            .header(CONTENT_LENGTH, "2")
            .body(Full::new(Bytes::new()))
            .expect("request");

        let ingested = block_on(ingest(
            request,
            HandlerConfig::default(),
            None::<std::future::Ready<()>>,
        ))
        .expect("policy is Ok");

        assert!(matches!(
            ingested,
            Ingested::Rejected {
                policy: RequestPolicyError::ConflictingContentLength,
                ..
            }
        ));
    }

    #[test]
    fn limited_overflow_without_content_length_is_rejected() {
        let request = Request::new(Full::new(Bytes::from_static(b"123456789")));
        let config = HandlerConfig::default().with_max_request_body_size(8);

        let ingested =
            block_on(ingest(request, config, None::<std::future::Ready<()>>))
                .expect("policy is Ok");

        assert!(matches!(
            ingested,
            Ingested::Rejected {
                policy: RequestPolicyError::BodyTooLarge { limit: 8 },
                ..
            }
        ));
    }

    #[test]
    fn timeout_wins_when_the_body_is_still_pending() {
        let request = Request::new(PendingBody);
        let config = HandlerConfig::default().with_request_body_timeout_ns(1);

        let ingested =
            block_on(ingest(request, config, Some(std::future::ready(()))))
                .expect("policy is Ok");

        assert!(matches!(
            ingested,
            Ingested::Rejected {
                policy: RequestPolicyError::BodyReadTimeout { nanoseconds: 1 },
                ..
            }
        ));
    }

    #[test]
    fn collect_wins_when_the_body_and_expiry_are_both_ready() {
        let request = Request::new(Full::new(Bytes::from_static(b"ok")));
        let config = HandlerConfig::default().with_request_body_timeout_ns(1);

        let ingested =
            block_on(ingest(request, config, Some(std::future::ready(()))))
                .expect("body ready");

        assert!(matches!(
            ingested,
            Ingested::Collected { ref body, .. } if body.as_ref() == b"ok"
        ));
    }

    #[test]
    fn collect_wins_when_the_expiry_is_still_pending() {
        let request = Request::new(Full::new(Bytes::from_static(b"ok")));
        let config = HandlerConfig::default().with_request_body_timeout_ns(1);

        let ingested =
            block_on(ingest(request, config, Some(std::future::pending())))
                .expect("body ready");

        assert!(matches!(
            ingested,
            Ingested::Collected { ref body, .. } if body.as_ref() == b"ok"
        ));
    }

    #[test]
    fn a_transport_error_is_returned_boxed() {
        let request = Request::new(FailBody);

        let error = block_on(ingest(
            request,
            HandlerConfig::default(),
            None::<std::future::Ready<()>>,
        ))
        .expect_err("transport is Err");

        assert!(error.is::<std::io::Error>());
    }
}
