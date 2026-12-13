DEFINE FIELD IF NOT EXISTS failure_category ON crawl_url TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS failure_category ON crawl_url_attempt TYPE none | string PERMISSIONS FULL;

UPDATE crawl_url SET failure_category = 'language-policy'
WHERE error != NONE AND string::contains(error, 'language policy');
UPDATE crawl_url SET failure_category = 'bot-challenge'
WHERE error != NONE AND string::contains(error, 'bot challenge');
UPDATE crawl_url SET failure_category = 'http-404'
WHERE error != NONE AND string::contains(error, 'http 404');
UPDATE crawl_url SET failure_category = 'http-5xx'
WHERE error != NONE AND string::contains(error, 'http 5');
UPDATE crawl_url SET failure_category = 'navigation'
WHERE error != NONE AND string::contains(error, 'navigation');
UPDATE crawl_url SET failure_category = 'extraction'
WHERE error != NONE AND string::contains(error, 'extract');

UPDATE crawl_url_attempt SET failure_category = 'language-policy'
WHERE error != NONE AND string::contains(error, 'language policy');
UPDATE crawl_url_attempt SET failure_category = 'bot-challenge'
WHERE error != NONE AND string::contains(error, 'bot challenge');
UPDATE crawl_url_attempt SET failure_category = 'http-404'
WHERE error != NONE AND string::contains(error, 'http 404');
UPDATE crawl_url_attempt SET failure_category = 'http-5xx'
WHERE error != NONE AND string::contains(error, 'http 5');
UPDATE crawl_url_attempt SET failure_category = 'navigation'
WHERE error != NONE AND string::contains(error, 'navigation');
UPDATE crawl_url_attempt SET failure_category = 'extraction'
WHERE error != NONE AND string::contains(error, 'extract');
