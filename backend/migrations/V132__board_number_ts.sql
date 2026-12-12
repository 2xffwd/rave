-- When a card's content event came (origin_server_ts, ms): two cards with
-- the same number are ranked by it, not by the `created_ts` a member writes
-- into the card (tasks::marks::fix_numbers).
ALTER TABLE board_cards ADD COLUMN content_ts INTEGER;
UPDATE board_cards SET content_ts = updated_ts;

-- A number another member wrote far above the board's own (up to the
-- highest a card can have) no longer counts as given: the board's top is
-- worked out again from its cards' numbers (tasks::marks::next_number).
UPDATE task_lists SET top_number = 0
WHERE kind = 'matrix'
  AND top_number > 2 * (SELECT COUNT(*) FROM board_cards WHERE board_cards.list_id = task_lists.id) + 1000;
