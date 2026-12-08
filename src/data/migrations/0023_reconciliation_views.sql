CREATE VIEW IF NOT EXISTS v_address_owner_role AS
SELECT
    a.address,
    CASE
        WHEN a.wallet_id IS NOT NULL THEN 'local_wallet'
        WHEN a.exchange_id IS NOT NULL THEN 'local_exchange'
        ELSE 'external'
    END AS owner_role,
    a.exchange_id AS exchange_provider_id,
    a.wallet_id,
    w.platform AS wallet_platform,
    w.custody_model AS wallet_custody,
    e.custody_model AS exchange_custody,
    CASE
        WHEN a.description LIKE '%cold%' THEN 'cold'
        WHEN a.description LIKE '%hot%' THEN 'hot'
        WHEN a.description LIKE '%proof-of-reserves%' THEN 'por'
        WHEN a.description LIKE '%safu%' THEN 'safu'
        WHEN a.description LIKE '%exchange wallet%' THEN 'exchange'
        WHEN a.chain_tx_count = 0 THEN 'unknown'
        WHEN a.chain_tx_count <= 2 THEN 'fresh'
        WHEN a.chain_tx_count >= 100000 THEN 'busy'
        ELSE 'normal'
    END AS activity_role,
    a.chain_tx_count,
    a.chain_funded_txo_count
FROM addresses a
LEFT JOIN wallets_types w ON w.id = a.wallet_id
LEFT JOIN exchanges_types e ON e.id = a.exchange_id;

CREATE VIEW IF NOT EXISTS v_transaction_input_roles AS
SELECT
    i.transaction_id,
    i.input_index AS position,
    i.prevout_scriptpubkey_address AS address,
    COALESCE(r.owner_role, 'external') AS role,
    r.exchange_provider_id,
    r.wallet_id,
    r.activity_role,
    COALESCE(i.prevout_value, 0) AS value_sats
FROM transaction_inputs i
LEFT JOIN v_address_owner_role r ON r.address = i.prevout_scriptpubkey_address
WHERE i.prevout_scriptpubkey_address IS NOT NULL
  AND trim(i.prevout_scriptpubkey_address) <> ''
  AND COALESCE(i.prevout_value, 0) > 0;

CREATE VIEW IF NOT EXISTS v_transaction_output_roles AS
SELECT
    o.transaction_id,
    o.output_index AS position,
    o.scriptpubkey_address AS address,
    CASE
        WHEN o.scriptpubkey_type = 'op_return' THEN 'op_return'
        ELSE COALESCE(r.owner_role, 'external')
    END AS role,
    r.exchange_provider_id,
    r.wallet_id,
    r.activity_role,
    o.value AS value_sats
FROM transaction_outputs o
LEFT JOIN v_address_owner_role r ON r.address = o.scriptpubkey_address
WHERE o.value > 0
  AND o.scriptpubkey_type <> 'op_return'
  AND o.scriptpubkey_address IS NOT NULL
  AND trim(o.scriptpubkey_address) <> '';

CREATE VIEW IF NOT EXISTS v_transaction_flow AS
SELECT
    t.id AS transaction_id,
    t.txid,
    t.fee,
    t.block_time,
    COALESCE(t.block_time, unixepoch(t.synced_at)) AS relevant_time,
    t.confirmed,
    t.weight,
    CASE WHEN t.weight > 0 THEN t.fee * 4.0 / t.weight END AS fee_rate_sat_vb,
    (SELECT COUNT(*) FROM transaction_inputs i
      WHERE i.transaction_id = t.id) AS input_count,
    (SELECT COUNT(*) FROM v_transaction_output_roles o
      WHERE o.transaction_id = t.id) AS output_count,
    (SELECT MAX(c) FROM (
        SELECT COUNT(*) AS c FROM v_transaction_output_roles o
        WHERE o.transaction_id = t.id
        GROUP BY o.value_sats
    )) AS max_equal_outputs,
    COALESCE((SELECT SUM(v.value_sats) FROM v_transaction_output_roles v
        WHERE v.transaction_id = t.id
          AND v.role = 'local_wallet'), 0) AS wallet_received_sats,
    COALESCE((SELECT SUM(v.value_sats) FROM v_transaction_input_roles v
        WHERE v.transaction_id = t.id
          AND v.role = 'local_wallet'), 0) AS wallet_spent_sats,
    COALESCE((SELECT SUM(v.value_sats) FROM v_transaction_output_roles v
        WHERE v.transaction_id = t.id
          AND v.role = 'local_exchange'), 0) AS exchange_received_sats,
    COALESCE((SELECT SUM(v.value_sats) FROM v_transaction_input_roles v
        WHERE v.transaction_id = t.id
          AND v.role = 'local_exchange'), 0) AS exchange_spent_sats,
    COALESCE((SELECT SUM(v.value_sats) FROM v_transaction_output_roles v
        WHERE v.transaction_id = t.id
          AND v.role = 'external'), 0) AS external_received_sats,
    COALESCE((SELECT SUM(v.value_sats) FROM v_transaction_input_roles v
        WHERE v.transaction_id = t.id
          AND v.role = 'external'), 0) AS external_spent_sats,
    (SELECT COUNT(DISTINCT o.address)
       FROM v_transaction_output_roles o
      WHERE o.transaction_id = t.id
        AND o.address IN (
            SELECT i.address FROM v_transaction_input_roles i
             WHERE i.transaction_id = t.id
        )) AS change_address_count
FROM transactions t;

CREATE VIEW IF NOT EXISTS v_exchange_ledger_enriched AS
SELECT
    t.id AS transaction_id,
    t.exchange_id,
    a.provider_id,
    t.fingerprint,
    t.timestamp,
    t.tx_type,
    t.amount_sats,
    t.currency,
    t.fee,
    t.fee_currency,
    t.tx_hash,
    t.description,
    t.raw_data,
    t.match_state,
    CASE t.tx_type
        WHEN 'withdrawal' THEN 'destination'
        WHEN 'deposit' THEN 'source'
    END AS counterparty_role,
    CASE t.tx_type
        WHEN 'withdrawal' THEN CASE WHEN json_valid(t.raw_data) THEN COALESCE(
            json_extract(t.raw_data, '$.Address'),
            json_extract(t.raw_data, '$.address'),
            json_extract(t.raw_data, '$.Destination Address'),
            json_extract(t.raw_data, '$.Address (BTC)'),
            json_extract(t.raw_data, '$.Wallet Address'),
            json_extract(t.raw_data, '$.To Address'),
            (
                SELECT MIN(j.value)
                  FROM json_each(t.raw_data) j
                 WHERE j.type = 'text'
                   AND (j.key LIKE '%ddress%' OR j.key LIKE '%estination%'
                        OR j.key LIKE '%To %')
                   AND (
                       (length(j.value) BETWEEN 26 AND 35
                        AND (j.value GLOB '1*' OR j.value GLOB '3*'))
                       OR
                       (length(j.value) BETWEEN 14 AND 90
                        AND (j.value GLOB 'bc1*' OR j.value GLOB 'BC1*'))
                   )
            )
        ) END
        WHEN 'deposit' THEN CASE WHEN json_valid(t.raw_data) THEN COALESCE(
            json_extract(t.raw_data, '$.Source Address'),
            json_extract(t.raw_data, '$.From Address'),
            json_extract(t.raw_data, '$.Address'),
            json_extract(t.raw_data, '$.address'),
            json_extract(t.raw_data, '$.Source'),
            (
                SELECT MIN(j.value)
                  FROM json_each(t.raw_data) j
                 WHERE j.type = 'text'
                   AND (j.key LIKE '%ddress%' OR j.key LIKE '%ource%'
                        OR j.key LIKE '%From %')
                   AND (
                       (length(j.value) BETWEEN 26 AND 35
                        AND (j.value GLOB '1*' OR j.value GLOB '3*'))
                       OR
                       (length(j.value) BETWEEN 14 AND 90
                        AND (j.value GLOB 'bc1*' OR j.value GLOB 'BC1*'))
                   )
            )
        ) END
    END AS counterparty_address,
    CASE WHEN json_valid(t.raw_data) THEN COALESCE(
        json_extract(t.raw_data, '$.Network'),
        json_extract(t.raw_data, '$.network')
    ) END AS network,
    CASE WHEN json_valid(t.raw_data) THEN COALESCE(
        json_extract(t.raw_data, '$.Status'),
        json_extract(t.raw_data, '$.State'),
        json_extract(t.raw_data, '$.status')
    ) END AS status,
    CASE WHEN json_valid(t.raw_data) THEN COALESCE(
        json_extract(t.raw_data, '$.Bill ID'),
        json_extract(t.raw_data, '$.Order ID'),
        json_extract(t.raw_data, '$.order_id'),
        json_extract(t.raw_data, '$.Reference')
    ) END AS external_order_id
FROM exchange_transactions t
JOIN exchange_accounts a ON a.id = t.exchange_id;

CREATE VIEW IF NOT EXISTS v_exchange_account_counterparties AS
SELECT
    exchange_id,
    counterparty_address,
    tx_type,
    COUNT(*) AS seen_count,
    MIN(timestamp) AS first_seen_at,
    MAX(timestamp) AS last_seen_at
FROM v_exchange_ledger_enriched
WHERE counterparty_address IS NOT NULL
GROUP BY exchange_id, counterparty_address, tx_type;

CREATE VIEW IF NOT EXISTS v_exchange_ledger_price AS
SELECT
    p.transaction_id,
    p.timestamp,
    p.amount_sats,
    p.fiat_amount,
    p.fiat_currency,
    p.usd_price_at_tx,
    p.implied_usd_price,
    CASE
        WHEN p.implied_usd_price IS NOT NULL AND p.usd_price_at_tx > 0
        THEN ABS(p.implied_usd_price - p.usd_price_at_tx) / p.usd_price_at_tx
    END AS price_deviation
FROM (
    SELECT
        t.id AS transaction_id,
        t.timestamp,
        t.amount_sats,
        t.fiat_amount,
        t.fiat_currency,
        (SELECT h.close
           FROM historical_prices h
          WHERE h.symbol = 'USD' AND h.close_time <= t.timestamp
          ORDER BY h.close_time DESC
          LIMIT 1) AS usd_price_at_tx,
        CASE
            WHEN t.amount_sats <> 0 AND t.fiat_amount IS NOT NULL
            THEN ABS(t.fiat_amount) * COALESCE(
                CASE WHEN UPPER(t.fiat_currency) = 'USD' THEN 1.0 END,
                (SELECT r.rate
                   FROM fiat_exchange_rates r
                  WHERE r.base = UPPER(t.fiat_currency)
                    AND r.quote = 'USD'
                    AND r.rate_date <= date(t.timestamp, 'unixepoch')
                  ORDER BY r.rate_date DESC
                  LIMIT 1)
            ) / (
                (ABS(t.amount_sats) + CASE
                    WHEN UPPER(COALESCE(t.fee_currency, '')) IN ('BTC', 'XBT')
                    THEN ABS(COALESCE(t.fee, 0)) ELSE 0 END) / 100000000.0
            )
        END AS implied_usd_price
    FROM exchange_transactions t
    WHERE t.fiat_amount IS NOT NULL
      AND t.fiat_currency IS NOT NULL
      AND t.amount_sats <> 0
) AS p;
