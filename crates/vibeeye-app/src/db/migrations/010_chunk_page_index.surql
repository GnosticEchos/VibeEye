-- 010: record-link index on chunk.page. Hybrid rerank filters chunks by
-- candidate pages (page IN $page_ids); without this index the group index
-- scans every chunk in the group (~4s at 112k chunks).
DEFINE INDEX IF NOT EXISTS idx_chunk_page ON chunk FIELDS page;
