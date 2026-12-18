-- Version 1 of the store. Sizes are of 1.3 million real requests.
--
-- Facts are in `request`, `reading` and `record`. `n` counts every change to any of
-- them: a fact that is replaced by a better copy gets a new `n`, so following the
-- changes is reading on from one. Everything else is worked out from the facts.
--
-- 0 stands for "none" where a column holds an id.

-- One row. A Pacer of any version reads `id`, so that column stays as it is.
CREATE TABLE meta (
    id TEXT NOT NULL,
    changes INTEGER NOT NULL,        -- the last `n`, and the revision
    counting INTEGER NOT NULL,       -- the counting rules the totals follow (counting.rs)
    projects INTEGER                 -- the version of the project rules
) STRICT;

-- Every text that repeats, once. An id of 128 bits is a blob of 17 bytes (pack.rs).
CREATE TABLE text (id INTEGER PRIMARY KEY, text ANY NOT NULL UNIQUE) STRICT;

-- What facts say that others say too, such as the machine, the session, the model and
-- the agent's version, as a list of texts like `"client":"2.1.352"` (said.rs). A
-- million requests have 20,000 such texts and 43,000 such lists.
CREATE TABLE said (id INTEGER PRIMARY KEY, parts BLOB NOT NULL UNIQUE) STRICT;

CREATE TABLE request (
    n INTEGER PRIMARY KEY,
    grp INTEGER NOT NULL,            -- the same for every copy of one request
    used INTEGER,                    -- the `usage` it is counted in
    settled INTEGER,                 -- when it is counted together with another copy: its time
    said INTEGER NOT NULL,
    at INTEGER NOT NULL,
    request ANY,                     -- NULL: the provider gave none, and `message` is ours
    message ANY,
    turn INTEGER NOT NULL,
    input INTEGER,
    output INTEGER,
    cache_read INTEGER,
    cache_5m INTEGER,
    cache_1h INTEGER,
    mixed INTEGER,
    thinking INTEGER,
    rest TEXT                        -- JSON: what few requests have
) STRICT;
CREATE INDEX request_grp ON request (grp);
CREATE INDEX request_used ON request (used) WHERE used IS NOT NULL;

-- Readings of limits. Those that name no account are `open`: whose they are depends
-- on links that may come later, and `series` follows that.
CREATE TABLE reading (
    n INTEGER PRIMARY KEY,
    hash INTEGER NOT NULL,           -- of its key
    series INTEGER NOT NULL,
    said INTEGER NOT NULL,
    session INTEGER NOT NULL,
    at INTEGER NOT NULL,
    fraction ANY,
    resets INTEGER,
    rest TEXT,
    open INTEGER NOT NULL
) STRICT;
CREATE INDEX reading_hash ON reading (hash);
CREATE INDEX reading_series ON reading (series, at);
CREATE INDEX reading_open_session ON reading (session, at) WHERE open;
CREATE INDEX reading_open ON reading (at) WHERE open;

-- One limit as one source sees it.
CREATE TABLE series (
    id INTEGER PRIMARY KEY,
    key TEXT NOT NULL UNIQUE,        -- LimitReading::series
    "limit" INTEGER NOT NULL,        -- a text that names its LimitId
    account INTEGER NOT NULL
) STRICT;
CREATE INDEX series_limit ON series ("limit");

-- Facts there are few of, and settings, as JSON.
CREATE TABLE record (
    n INTEGER PRIMARY KEY,
    hash INTEGER NOT NULL,           -- of its key
    kind TEXT NOT NULL,
    about INTEGER NOT NULL,          -- a text that names the session, login or folder
    at INTEGER NOT NULL,
    body TEXT NOT NULL
) STRICT;
CREATE INDEX record_hash ON record (hash);
CREATE INDEX record_kind ON record (kind, at);
CREATE INDEX record_about ON record (about, at) WHERE about <> 0;

-- What requests were made with and where. Its project is kept here and not in
-- `usage`, so that learning what a folder is changes one row.
CREATE TABLE work (
    id INTEGER PRIMARY KEY,
    provider INTEGER NOT NULL,
    session INTEGER NOT NULL,
    model INTEGER NOT NULL,
    place INTEGER NOT NULL,
    UNIQUE (session, model, place, provider)
) STRICT;
CREATE TABLE model (
    id INTEGER PRIMARY KEY,
    provider INTEGER NOT NULL,
    name INTEGER NOT NULL,
    requests INTEGER NOT NULL,       -- how many stored requests say this
    version INTEGER NOT NULL,        -- Deriver::cost_version their costs follow
    target INTEGER,                  -- the one `reprice` is being worked out for
    UNIQUE (name, provider)
) STRICT;
-- A folder on the machines that know of it.
CREATE TABLE place (
    id INTEGER PRIMARY KEY,
    folder INTEGER NOT NULL,
    writers INTEGER NOT NULL,        -- a JSON list
    project INTEGER NOT NULL,
    requests INTEGER NOT NULL,       -- how many stored requests say this
    UNIQUE (folder, writers)
) STRICT;

-- Sums per quarter hour: 50,000 rows for those 1.3 million requests. `items` counts
-- what was summed, `first` and `last` say when that was. For each kind of token the
-- sum, and how many of the items reported it.
CREATE TABLE usage (
    slot INTEGER NOT NULL,
    work INTEGER NOT NULL,
    account INTEGER NOT NULL,
    id INTEGER NOT NULL UNIQUE,
    items INTEGER NOT NULL,
    first INTEGER NOT NULL,
    last INTEGER NOT NULL,
    requests INTEGER NOT NULL,
    cost INTEGER NOT NULL,
    unpriced INTEGER NOT NULL,
    input INTEGER NOT NULL,
    output INTEGER NOT NULL,
    cache_read INTEGER NOT NULL,
    cache_5m INTEGER NOT NULL,
    cache_1h INTEGER NOT NULL,
    mixed INTEGER NOT NULL,
    thinking INTEGER NOT NULL,
    input_of INTEGER NOT NULL,
    output_of INTEGER NOT NULL,
    cache_read_of INTEGER NOT NULL,
    cache_5m_of INTEGER NOT NULL,
    cache_1h_of INTEGER NOT NULL,
    mixed_of INTEGER NOT NULL,
    thinking_of INTEGER NOT NULL,
    PRIMARY KEY (slot, work, account)
) STRICT, WITHOUT ROWID;
CREATE INDEX usage_work ON usage (work);

-- Totals (`record` of kind `total`) that are counted, because no request is known
-- that they cover.
CREATE TABLE standing (n INTEGER PRIMARY KEY, used INTEGER NOT NULL, at INTEGER NOT NULL) STRICT;
CREATE INDEX standing_used ON standing (used);

-- New costs of `usage` rows while they are being worked out (rederive.rs). `upto` is
-- the last request that is in them, NULL when all are.
CREATE TABLE reprice (
    used INTEGER PRIMARY KEY,
    upto INTEGER,
    cost INTEGER NOT NULL,
    unpriced INTEGER NOT NULL
) STRICT;

CREATE TABLE checkpoint (
    source TEXT NOT NULL,
    item TEXT NOT NULL,
    state BLOB NOT NULL,
    PRIMARY KEY (source, item)
) STRICT, WITHOUT ROWID;
