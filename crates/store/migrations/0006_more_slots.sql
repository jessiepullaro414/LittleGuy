-- More places to wear things: the body (the list left it out, so a sweater
-- could never be worn) and the back. Keep it in step with the character
-- crate's `Slot`; a rewards test wears something in each. SQLite can't
-- change a constraint, so the table is copied.
CREATE TABLE equipped_new (
    character_id  TEXT NOT NULL,
    slot          TEXT NOT NULL CHECK (slot IN ('head', 'face', 'waist', 'body', 'feet', 'back')),
    item_id       TEXT NOT NULL REFERENCES character_inventory(item_id) ON DELETE CASCADE,
    equipped_ms   INTEGER NOT NULL,
    PRIMARY KEY (character_id, slot)
) STRICT;
INSERT INTO equipped_new (character_id, slot, item_id, equipped_ms)
    SELECT character_id, slot, item_id, equipped_ms FROM equipped;
DROP TABLE equipped;
ALTER TABLE equipped_new RENAME TO equipped;
