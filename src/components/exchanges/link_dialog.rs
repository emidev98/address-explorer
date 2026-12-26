use super::*;
use crate::components::TxHashButton;
use crate::domain::exchange::OnChainLinkCandidateView;
use dioxus::prelude::*;

#[derive(Debug, Clone, PartialEq, Eq)]
struct LinkReuseConfirmation {
    txid: String,
    info: ExchangeDuplicateInfo,
}
impl LinkReuseConfirmation {
    fn new(txid: String, info: ExchangeDuplicateInfo) -> Self {
        Self { txid, info }
    }
}

/// Manual on-chain linking modal.
#[component]
pub fn ExchangeLinkDialog(
    transaction: ExchangeTransaction,
    on_close: EventHandler<()>,
    on_changed: EventHandler<()>,
) -> Element {
    let mut toast = use_toast();
    let mut search = use_signal(String::new);
    let mut loading = use_signal(|| false);
    let mut indexing = use_signal(|| false);
    let mut duplicate = use_signal(|| Option::<LinkReuseConfirmation>::None);
    let tx_id = transaction.id;
    let current_txid = transaction
        .on_chain_link
        .as_ref()
        .map(|link| link.txid.clone())
        .or_else(|| transaction.matched_tx_id.clone());
    let mut candidates = use_resource(move || {
        let search = search();
        async move {
            exchange_link_candidates_api(tx_id, search)
                .await
                .map_err(|error| error.to_string())
        }
    });
    let link = use_callback(move |(txid, allow_duplicate): (String, bool)| {
        if *loading.read() || *indexing.read() {
            return;
        }
        loading.set(true);
        let requested_txid = txid.clone();
        spawn(async move {
            match link_exchange_transaction_api(tx_id, txid, allow_duplicate).await {
                Ok(ExchangeLinkOutcome::Linked(_)) => {
                    loading.set(false);
                    duplicate.set(None);
                    on_changed.call(());
                }
                Ok(ExchangeLinkOutcome::Duplicate(info)) => {
                    loading.set(false);
                    duplicate.set(Some(LinkReuseConfirmation::new(requested_txid, info)));
                }
                Err(error) => {
                    loading.set(false);
                    toast.error(format!("Could not link the transaction: {error}"));
                }
            }
        });
    });
    let clear = move |_| {
        if *loading.read() || *indexing.read() {
            return;
        }
        loading.set(true);
        spawn(async move {
            match clear_exchange_transaction_link_api(tx_id).await {
                Ok(_) => {
                    loading.set(false);
                    on_changed.call(());
                }
                Err(error) => {
                    loading.set(false);
                    toast.error(format!("Could not clear the on-chain link: {error}"));
                }
            }
        });
    };
    let index = move |_| {
        if *loading.read() || *indexing.read() {
            return;
        }
        indexing.set(true);
        spawn(async move {
            match index_exchange_link_gap_api(tx_id).await {
                Ok(summary) => {
                    let restart = summary.fetched > 0;
                    let (kind, message) = gap_index_toast(&summary);
                    toast.show(kind, message);
                    indexing.set(false);
                    if restart {
                        candidates.restart();
                    }
                }
                Err(error) => {
                    indexing.set(false);
                    toast.error(format!("Could not index the surrounding blocks: {error}"));
                }
            }
        });
    };
    let candidate_list = candidates();
    let privacy_mode = use_privacy_mode();
    let current_txid_for_table = current_txid.clone();
    rsx! {
        Modal {
            title: "Link on-chain transaction".to_string(),
            class: "md3-exchange-link-dialog".to_string(),
            on_close: move |_| on_close.call(()),
            div { class: "md3-exchange-link-summary",
                div {
                    span { class: "text-body-small text-on-surface-variant", "Exchange row" }
                    strong {
                        ProtectedText {
                            parts: vec![
                                TextPart::plain(format!("{} · ", transaction.tx_type.as_str())),
                                TextPart::private(format_btc(transaction.amount_sats)),
                                TextPart::plain(
                                    format!(" · {}", civil_time::format_datetime(transaction.timestamp)),
                                ),
                            ],
                        }
                    }
                }
                div {
                    span { class: "text-body-small text-on-surface-variant", "Current on-chain link" }
                    strong {
                        "{current_txid.as_deref().map(format_tx_hash).unwrap_or_else(|| \"-\".to_string())}"
                    }
                }
            }
            label { class: "text-body-small text-on-surface-variant", "Search cached transactions" }
            div { class: "md3-text-field",
                input {
                    class: "md3-input",
                    value: "{search}",
                    placeholder: "txid, date, address, amount",
                    oninput: move |event| search.set(event.value()),
                }
            }
            match candidate_list {
                None => rsx! {
                    p { class: "text-body-medium text-on-surface-variant", "Loading candidates..." }
                },
                Some(Err(error)) => rsx! {
                    p { class: "text-body-medium md3-exchange-error", "{error}" }
                },
                Some(Ok(list)) if list.is_empty() => rsx! {
                    p { class: "text-body-medium text-on-surface-variant",
                        if search().trim().is_empty() {
                            "No cached candidates found."
                        } else {
                            "No cached on-chain transaction matches this search."
                        }
                    }
                    if search().trim().is_empty()
                        && matches!(
                            transaction.tx_type,
                            ExchangeTxType::Deposit | ExchangeTxType::Withdrawal
                        )
                    {
                        button {
                            r#type: "button",
                            class: "md3-button-tonal",
                            disabled: *indexing.read(),
                            onclick: index,
                            if *indexing.read() {
                                "Indexing…"
                            } else {
                                "Index surrounding blocks"
                            }
                        }
                    }
                },
                Some(Ok(list)) => {
                    let total = list.len();
                    let visible = list.into_iter().take(MAX_LINK_CANDIDATES).collect::<Vec<_>>();
                    rsx! {
                        if total > MAX_LINK_CANDIDATES {
                            p { class: "text-body-small text-on-surface-variant",
                                "Showing the {MAX_LINK_CANDIDATES} best matches; refine the search to see the rest."
                            }
                        }
                        div { class: "md3-table-container md3-exchange-link-table",
                            table { class: "md3-table",
                                thead {
                                    tr {
                                        th { "Link" }
                                        th { "Addresses" }
                                        th { "Likely" }
                                        th { "On-chain tx" }
                                        th { "Time (UTC)" }
                                        th { "Balance" }
                                    }
                                }
                                tbody {
                                    for candidate in visible {
                                        {
                                            let is_current = current_txid_for_table.as_deref()
                                                == Some(candidate.txid.as_str());
                                            let candidate_txid = candidate.txid.clone();
                                            rsx! {
                                                tr {
                                                    td {
                                                        button {
                                                            r#type: "button",
                                                            class: if is_current { "md3-button-tonal" } else { "md3-button-filled" },
                                                            disabled: is_current || *loading.read(),
                                                            onclick: move |_| {
                                                                link.call((candidate_txid.clone(), false));
                                                            },
                                                            if is_current {
                                                                "Linked"
                                                            } else {
                                                                "Link"
                                                            }
                                                        }
                                                    }
                                                    td {
                                                        div { class: "md3-exchange-address-chips",
                                                            for address in &candidate.local_addresses {
                                                                span { class: "md3-exchange-chip",
                                                                    if let Some(label) = &address.label {
                                                                        "{label} ({format_address(&address.address)})"
                                                                    } else {
                                                                        "{format_address(&address.address)}"
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                    td {
                                                        div { class: "md3-exchange-evidence",
                                                            "{candidate.likeliness:.3}"
                                                            for label in candidate_evidence_labels(&candidate) {
                                                                span { class: "md3-exchange-chip", "{label}" }
                                                            }
                                                            if let Some(deviation) = candidate.price_deviation {
                                                                span { class: "md3-exchange-chip",
                                                                    "Price "
                                                                    PrivateValue { text: format!("±{}%", deviation * 100.0) }
                                                                }
                                                            }
                                                        }
                                                    }
                                                    td { TxHashButton { hash: Some(candidate.txid.clone()) } }
                                                    td { "{civil_time::format_day_month_datetime(candidate.block_time)}" }
                                                    td {
                                                        div { class: "md3-exchange-candidate-balance",
                                                            strong {
                                                                PrivateValue { text: format_btc(candidate.known_movement_sats) }
                                                            }
                                                            span {
                                                                "Fee "
                                                                PrivateValue { text: format_btc(candidate.fee_sats) }
                                                            }
                                                            if let Some(delta) = candidate.amount_delta_sats {
                                                                span {
                                                                    "Delta "
                                                                    PrivateValue { text: format!("{delta} sats") }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "md3-dialog-actions",
                button {
                    r#type: "button",
                    class: "md3-button-text",
                    onclick: move |_| on_close.call(()),
                    "Cancel"
                }
                button {
                    r#type: "button",
                    class: "md3-button-tonal",
                    disabled: current_txid.is_none()
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                || * loading.read(),
                    onclick: clear,
                    "Clear link"
                }
            }
        }
        if let Some(confirmation) = duplicate() {
            ConfirmDialog {
                title: "Reuse on-chain transaction"
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        .to_string(),
                message: if privacy_mode.enabled() { "This on-chain transaction is already linked to another exchange row. Link this row to the same transaction too?"
                    .to_string() } else { format!(
                    "This on-chain transaction is already linked to another exchange row: {}. Link this row to the same transaction too?",
                    duplicate_summary(&confirmation.info),
                ) },
                confirm_text: "Link anyway".to_string(),
                cancel_text: "Cancel".to_string(),
                on_cancel: move |_| duplicate.set(None),
                on_confirm: move |_| {
                    link.call((confirmation.txid.clone(), true));
                },
            }
        }
    }
}

/// Evidence chips for one candidate, in stable display order: counterparty,
/// provider, wallet destination, change, consolidation, pending, and
/// already linked.
fn candidate_evidence_labels(candidate: &OnChainLinkCandidateView) -> Vec<&'static str> {
    let mut labels = Vec::new();
    if candidate.counterparty_match {
        labels.push(if candidate.counterparty_owned {
            "Counterparty owned"
        } else {
            "Counterparty"
        });
    }
    if candidate.provider_match {
        labels.push("Provider");
    }
    if candidate.wallet_destination {
        labels.push("Wallet destination");
    }
    if candidate.change {
        labels.push("Change");
    }
    if candidate.consolidation {
        labels.push("Consolidation");
    }
    if !candidate.confirmed {
        labels.push("Pending");
    }
    if candidate.is_already_linked {
        labels.push("Already linked");
    }
    labels
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate() -> OnChainLinkCandidateView {
        OnChainLinkCandidateView {
            txid: "tx".into(),
            local_addresses: Vec::new(),
            source: crate::domain::exchange::OnChainLinkSource::AmountDate,
            likeliness: 0.5,
            amount_delta_sats: None,
            timestamp_delta_seconds: 0,
            known_movement_sats: 0,
            fee_sats: 0,
            block_time: 0,
            is_already_linked: false,
            counterparty_address: None,
            counterparty_match: false,
            counterparty_owned: false,
            provider_match: false,
            wallet_destination: false,
            consolidation: false,
            change: false,
            confirmed: true,
            price_deviation: None,
        }
    }

    #[test]
    fn reuse_confirmation_keeps_requested_txid_and_duplicate_row() {
        let requested_txid = "requested-on-chain-txid".to_string();
        let info = ExchangeDuplicateInfo {
            transaction_id: 42,
            tx_type: ExchangeTxType::Deposit,
            amount_sats: 100_000,
            currency: "BTC".to_string(),
            timestamp: 1_700_000_000,
            tx_hash: None,
            description: Some("Already linked exchange row".to_string()),
        };
        let confirmation = LinkReuseConfirmation::new(requested_txid.clone(), info);
        assert_eq!(confirmation.txid, requested_txid);
        assert_ne!(confirmation.txid, 42.to_string());
        assert_eq!(confirmation.info.transaction_id, 42);
    }

    #[test]
    fn evidence_labels_follow_the_candidate_flags() {
        let mut value = candidate();
        assert!(candidate_evidence_labels(&value).is_empty());
        value.is_already_linked = true;
        assert_eq!(candidate_evidence_labels(&value), ["Already linked"]);
        value.counterparty_match = true;
        value.counterparty_owned = true;
        value.provider_match = true;
        value.wallet_destination = true;
        value.change = true;
        value.consolidation = true;
        value.confirmed = false;
        assert_eq!(
            candidate_evidence_labels(&value),
            [
                "Counterparty owned",
                "Provider",
                "Wallet destination",
                "Change",
                "Consolidation",
                "Pending",
                "Already linked",
            ]
        );
    }
}

/// Toast tone and text of one gap index outcome.
///
/// Partial failures, a rate limit, or the page cap downgrade a success to
/// information so the caveat is visible; failures on every address are an
/// error.
fn gap_index_toast(summary: &ExchangeGapIndexSummary) -> (ToastKind, String) {
    let all_failed = summary.addresses > 0
        && summary.fetched == 0
        && summary.failures.len() >= summary.addresses;
    if all_failed {
        let mut message = "Indexing failed for every address.".to_string();
        for failure in &summary.failures {
            message.push_str(&format!(" {}: {}.", failure.address, failure.error));
        }
        return (ToastKind::Error, message);
    }
    let (mut kind, mut message) = match summary.source {
        ExchangeGapIndexSource::Exact if summary.inserted > 0 => (
            ToastKind::Success,
            "Indexed the transaction from its exact hash.".to_string(),
        ),
        ExchangeGapIndexSource::Exact => (
            ToastKind::Info,
            "That transaction is already cached.".to_string(),
        ),
        ExchangeGapIndexSource::Window if summary.rate_limited && summary.fetched == 0 => (
            ToastKind::Info,
            "The rate limit stopped the block lookup.".to_string(),
        ),
        ExchangeGapIndexSource::Window if summary.inserted > 0 => (
            ToastKind::Success,
            format!(
                "Indexed {} confirmed transaction(s) in the surrounding blocks, {} newly stored.",
                summary.fetched, summary.inserted,
            ),
        ),
        ExchangeGapIndexSource::Window if summary.fetched > 0 => (
            ToastKind::Info,
            format!(
                "All {} confirmed transactions in the surrounding blocks are already cached.",
                summary.fetched,
            ),
        ),
        ExchangeGapIndexSource::Window => (
            ToastKind::Info,
            "No confirmed transaction was found in the surrounding blocks.".to_string(),
        ),
    };
    if !summary.failures.is_empty() {
        kind = if kind == ToastKind::Success {
            ToastKind::Info
        } else {
            kind
        };
        message.push_str(&format!(" {} address(es) failed:", summary.failures.len()));
        for failure in &summary.failures {
            message.push_str(&format!(" {}: {};", failure.address, failure.error));
        }
    }
    if summary.rate_limited {
        kind = ToastKind::Info;
        message.push_str(" The rate limit ended the walk; retry later.");
    }
    if summary.truncated {
        kind = ToastKind::Info;
        message.push_str(" The 100-page cap was reached; the block window may be partial.");
    }
    (kind, message)
}

#[cfg(test)]
mod gap_index_tests {
    use super::*;
    use crate::domain::exchange::ExchangeGapIndexFailure;

    fn summary(
        source: ExchangeGapIndexSource,
        addresses: usize,
        fetched: usize,
        inserted: usize,
    ) -> ExchangeGapIndexSummary {
        ExchangeGapIndexSummary {
            source,
            addresses,
            fetched,
            inserted,
            rate_limited: false,
            truncated: false,
            failures: Vec::new(),
        }
    }

    #[test]
    fn exact_success_and_already_cached_have_distinct_toasts() {
        let (kind, text) = gap_index_toast(&summary(ExchangeGapIndexSource::Exact, 1, 1, 1));
        assert_eq!(kind, ToastKind::Success);
        assert!(text.contains("exact hash"));
        let (kind, text) = gap_index_toast(&summary(ExchangeGapIndexSource::Exact, 1, 1, 0));
        assert_eq!(kind, ToastKind::Info);
        assert!(text.contains("already cached"));
    }

    #[test]
    fn window_success_cached_and_empty_have_distinct_toasts() {
        let (kind, text) = gap_index_toast(&summary(ExchangeGapIndexSource::Window, 1, 2, 1));
        assert_eq!(kind, ToastKind::Success);
        assert!(text.contains("2 confirmed"));
        assert!(text.contains("surrounding blocks"));
        let (kind, text) = gap_index_toast(&summary(ExchangeGapIndexSource::Window, 1, 2, 0));
        assert_eq!(kind, ToastKind::Info);
        assert!(text.contains("already cached"));
        let (kind, text) = gap_index_toast(&summary(ExchangeGapIndexSource::Window, 1, 0, 0));
        assert_eq!(kind, ToastKind::Info);
        assert!(text.contains("No confirmed transaction"));
        assert!(text.contains("surrounding blocks"));
    }

    #[test]
    fn partial_failures_rate_limit_and_truncation_add_warnings() {
        let mut partial = summary(ExchangeGapIndexSource::Window, 2, 1, 1);
        partial.failures.push(ExchangeGapIndexFailure {
            address: "bc1qother".to_string(),
            error: "boom".to_string(),
        });
        let (kind, text) = gap_index_toast(&partial);
        assert_eq!(kind, ToastKind::Info);
        assert!(text.contains("bc1qother: boom"));

        let mut limited = summary(ExchangeGapIndexSource::Window, 1, 0, 0);
        limited.rate_limited = true;
        let (kind, text) = gap_index_toast(&limited);
        assert_eq!(kind, ToastKind::Info);
        assert!(text.contains("rate limit"));
        assert!(text.contains("block lookup"));

        let mut cut = summary(ExchangeGapIndexSource::Window, 1, 0, 0);
        cut.truncated = true;
        let (kind, text) = gap_index_toast(&cut);
        assert_eq!(kind, ToastKind::Info);
        assert!(text.contains("100-page cap"));
    }

    #[test]
    fn every_address_failing_is_an_error() {
        let mut failed = summary(ExchangeGapIndexSource::Window, 2, 0, 0);
        failed.failures = vec![
            ExchangeGapIndexFailure {
                address: "bc1qa".to_string(),
                error: "one".to_string(),
            },
            ExchangeGapIndexFailure {
                address: "bc1qb".to_string(),
                error: "two".to_string(),
            },
        ];
        let (kind, text) = gap_index_toast(&failed);
        assert_eq!(kind, ToastKind::Error);
        assert!(text.contains("every address"));
        assert!(text.contains("bc1qb: two"));
    }
}
