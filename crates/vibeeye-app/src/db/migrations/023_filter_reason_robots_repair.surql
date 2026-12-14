-- Repair databases that already ran the first revision of 022.
--
-- That revision matched the broad `robots` rule after `robots noindex`, so a
-- stored canonical `robots-noindex` was downgraded to `robots`. The original
-- value is not always recoverable (a filtered noindex row usually has no
-- error text), so this restores it only where the error still carries the
-- page-level signal. It is a no-op on databases migrated with the fixed 022.
UPDATE crawl_url SET filter_reason = 'robots-noindex'
WHERE filter_reason = 'robots' AND error != NONE
    AND string::contains(string::lowercase(error), 'robots noindex');

UPDATE crawl_url_attempt SET filter_reason = 'robots-noindex'
WHERE filter_reason = 'robots' AND error != NONE
    AND string::contains(string::lowercase(error), 'robots noindex');
