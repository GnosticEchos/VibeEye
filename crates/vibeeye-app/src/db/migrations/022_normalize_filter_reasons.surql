-- Normalize legacy free-form filter reasons to the canonical vocabulary.
-- Rules are ordered most-specific first and the broad `robots` rule must not
-- touch a value already classified as page-level noindex: `robots-noindex`
-- contains `robots`, so without the guard it is downgraded to `robots`.
UPDATE crawl_url SET filter_reason = 'language-policy'
WHERE filter_reason != NONE AND string::contains(string::lowercase(filter_reason), 'language policy');
UPDATE crawl_url SET filter_reason = 'robots-noindex'
WHERE filter_reason != NONE AND (string::contains(string::lowercase(filter_reason), 'robots noindex')
    OR string::contains(string::lowercase(filter_reason), 'robots-noindex'));
UPDATE crawl_url SET filter_reason = 'robots'
WHERE filter_reason != NONE AND filter_reason != 'robots-noindex'
    AND string::contains(string::lowercase(filter_reason), 'robots');
UPDATE crawl_url SET filter_reason = 'non-content'
WHERE filter_reason != NONE AND string::contains(string::lowercase(filter_reason), 'non-content');
UPDATE crawl_url SET filter_reason = 'unsupported-document'
WHERE filter_reason != NONE AND string::contains(string::lowercase(filter_reason), 'document');
UPDATE crawl_url SET filter_reason = 'url-rule'
WHERE filter_reason != NONE AND (string::contains(string::lowercase(filter_reason), 'excluded by rule')
    OR string::contains(string::lowercase(filter_reason), 'url-rule'));

UPDATE crawl_url_attempt SET filter_reason = 'language-policy'
WHERE filter_reason != NONE AND string::contains(string::lowercase(filter_reason), 'language policy');
UPDATE crawl_url_attempt SET filter_reason = 'robots-noindex'
WHERE filter_reason != NONE AND (string::contains(string::lowercase(filter_reason), 'robots noindex')
    OR string::contains(string::lowercase(filter_reason), 'robots-noindex'));
UPDATE crawl_url_attempt SET filter_reason = 'robots'
WHERE filter_reason != NONE AND filter_reason != 'robots-noindex'
    AND string::contains(string::lowercase(filter_reason), 'robots');
UPDATE crawl_url_attempt SET filter_reason = 'non-content'
WHERE filter_reason != NONE AND string::contains(string::lowercase(filter_reason), 'non-content');
UPDATE crawl_url_attempt SET filter_reason = 'unsupported-document'
WHERE filter_reason != NONE AND string::contains(string::lowercase(filter_reason), 'document');
UPDATE crawl_url_attempt SET filter_reason = 'url-rule'
WHERE filter_reason != NONE AND (string::contains(string::lowercase(filter_reason), 'excluded by rule')
    OR string::contains(string::lowercase(filter_reason), 'url-rule'));
