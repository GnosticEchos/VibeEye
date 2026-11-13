-- Incremental crawling (6.7): freshness metadata on pages.
-- Skip identity = content_hash + pipeline_version; ETag/Last-Modified are
-- the cheap HTTP-layer short-circuit.

DEFINE FIELD IF NOT EXISTS etag ON page TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS last_modified ON page TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS content_hash ON page TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS pipeline_version ON page TYPE none | string PERMISSIONS FULL;
