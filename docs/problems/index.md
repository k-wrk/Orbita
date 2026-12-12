# Problem Types

Every error that Orbita itself produces for an API client is an [RFC 7807](https://www.rfc-editor.org/rfc/rfc7807)
`application/problem+json` document. Its `type` is a link to a heading on this page, and its `title`
is the standard HTTP reason phrase. Both are stable for a given status. See
[Error Responses](../guides/error-responses.md) for how a request is recognised as an API call and
how to send your own.

## bad-request

**400 Bad Request**. The request could not be understood.

## unauthorized

**401 Unauthorized**. Authentication is required or failed.

## forbidden

**403 Forbidden**. The request was understood but refused. Orbita sends it for a missing or invalid CSRF token (`code: csrf_token_invalid`) and for a bad or expired signed URL (`code: invalid_or_expired_signature`).

## not-found

**404 Not Found**. No route matches the path. Also what `ctx:problem(404, ...)` is for when a record does not exist.

## method-not-allowed

**405 Method Not Allowed**. The path exists but not for this HTTP method.

## request-timeout

**408 Request Timeout**. The request body took too long to arrive.

## payload-too-large

**413 Payload Too Large**. The request body is larger than the server accepts.

## unprocessable-entity

**422 Unprocessable Entity**. The request was well formed but its content failed validation. Use `ctx:problem(422, ...)` with an `errors` extension.

## too-many-requests

**429 Too Many Requests**. The rate limit was exceeded (`code: rate_limited`). The `Retry-After` header and the `retry_after` member give the wait in seconds.

## internal-server-error

**500 Internal Server Error**. The server failed. In production the body has no `detail`; the cause is only in the server log.

