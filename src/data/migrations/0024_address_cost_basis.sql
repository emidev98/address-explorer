-- Persisted cost-basis lots: exchange FIFO queues, withdrawal allocation
-- slices, and wallet receive lots. Values are stored in USD so a display
-- currency switch only converts at read time.
CREATE TABLE IF NOT EXISTS cost_basis_lot (
    id INTEGER PRIMARY KEY,
    scope TEXT NOT NULL CHECK (scope IN ('wallet', 'exchange', 'withdrawal')),
    owner_key TEXT NOT NULL,
    transaction_id INTEGER REFERENCES transactions(id) ON DELETE CASCADE,
    output_index INTEGER,
    source_id INTEGER REFERENCES exchange_transactions(id) ON DELETE CASCADE,
    sats INTEGER NOT NULL,
    basis_usd REAL,
    source_kind TEXT NOT NULL CHECK (source_kind IN ('fiat', 'price', 'withdrawal', 'short')),
    source_timestamp INTEGER NOT NULL,
    seq INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    CHECK (
        (scope = 'wallet' AND transaction_id IS NOT NULL AND output_index IS NOT NULL
            AND sats > 0 AND source_kind IN ('price', 'withdrawal')
            AND (source_kind = 'price' OR source_id IS NOT NULL))
        OR
        (scope = 'exchange' AND transaction_id IS NULL AND output_index IS NULL
            AND source_kind IN ('fiat', 'price', 'short')
            AND (source_kind <> 'fiat' OR source_id IS NOT NULL))
        OR
        (scope = 'withdrawal' AND transaction_id IS NULL AND output_index IS NULL
            AND source_id IS NOT NULL AND sats > 0 AND source_kind = 'withdrawal')
    )
);

CREATE INDEX IF NOT EXISTS idx_cost_basis_lot_owner
    ON cost_basis_lot(scope, owner_key);
CREATE INDEX IF NOT EXISTS idx_cost_basis_lot_source_time
    ON cost_basis_lot(source_timestamp);
CREATE INDEX IF NOT EXISTS idx_cost_basis_lot_source
    ON cost_basis_lot(source_kind, source_id);

-- The unspent-output rebuild checks every input by outpoint.
CREATE INDEX IF NOT EXISTS idx_transaction_inputs_prevout
    ON transaction_inputs(prev_txid, prev_vout);
