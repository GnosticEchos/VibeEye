UPDATE crawl_url SET failure_category = 'http-404'
WHERE error != NONE AND string::contains(string::lowercase(error), 'http 404');
UPDATE crawl_url SET failure_category = 'http-5xx'
WHERE error != NONE AND string::contains(string::lowercase(error), 'http 5');
UPDATE crawl_url_attempt SET failure_category = 'http-404'
WHERE error != NONE AND string::contains(string::lowercase(error), 'http 404');
UPDATE crawl_url_attempt SET failure_category = 'http-5xx'
WHERE error != NONE AND string::contains(string::lowercase(error), 'http 5');
