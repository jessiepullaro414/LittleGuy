-- Items that came from a cheat code are worn like any other, but were not
-- earned: they don't count towards achievements, and earning one for real
-- later still counts. (`source` can't get a new value without copying the
-- table, which would take everything off; it says 'achievement' for these.)
ALTER TABLE character_inventory
    ADD COLUMN cheat INTEGER NOT NULL DEFAULT 0 CHECK (cheat IN (0, 1));
