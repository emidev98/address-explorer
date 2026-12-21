//! Exchanges on-chain linking dialog: scoring weights, minimum, and tolerances.
use crate::api::settings::{get_on_chain_link_scoring_api, save_on_chain_link_scoring_api};
use crate::components::Modal;
use crate::domain::exchange::OnChainLinkScoringSettings;
use dioxus::prelude::*;
/// Modal dialog for on-chain linking weights, minimum score, and tolerances.
/// Loads the persisted settings when mounted and writes them only on explicit
/// Save, so closing discards unsaved edits and a failed save keeps the form.
#[component]
pub fn OnChainLinkingDialog(on_close: EventHandler<()>, on_saved: EventHandler<()>) -> Element {
    let mut scoring = use_signal(OnChainLinkScoringSettings::default);
    let mut scoring_saved = use_signal(OnChainLinkScoringSettings::default);
    let mut saving = use_signal(|| false);
    let mut save_error = use_signal(|| Option::<String>::None);
    let mut load = use_resource(move || async move {
        match get_on_chain_link_scoring_api().await {
            Ok(settings) => {
                scoring_saved.set(settings.clone());
                scoring.set(settings);
                Ok(())
            }
            Err(error) => Err(error.to_string()),
        }
    });
    let save = move |_| {
        if *saving.read() {
            return;
        }
        let next = scoring();
        if !next.is_valid() || next == scoring_saved() {
            return;
        }
        saving.set(true);
        save_error.set(None);
        spawn(async move {
            match save_on_chain_link_scoring_api(next).await {
                Ok(stored) => {
                    saving.set(false);
                    scoring_saved.set(stored.clone());
                    scoring.set(stored);
                    on_saved.call(());
                }
                Err(error) => {
                    saving.set(false);
                    save_error.set(Some(format!(
                        "Could not save on-chain linking settings: {error}"
                    )));
                }
            }
        });
    };
    let state = load();
    let saving_now = *saving.read();
    let content = match state {
        None => rsx! {
            p {
                class: "text-body-medium text-on-surface-variant",
                role: "status",
                aria_live: "polite",
                "Loading on-chain linking settings…"
            }
        },
        Some(Err(error)) => rsx! {
            p { class: "text-body-small md3-settings-error", role: "alert",
                "Could not load on-chain linking settings: {error}"
            }
            div { class: "md3-dialog-actions",
                button {
                    r#type: "button",
                    class: "md3-button-text",
                    onclick: move |_| on_close.call(()),
                    "Close"
                }
                button {
                    r#type: "button",
                    class: "md3-button-filled",
                    onclick: move |_| load.restart(),
                    "Retry"
                }
            }
        },
        Some(Ok(())) => {
            let scoring_now = scoring();
            let save_error_now = save_error();
            let invalid = !scoring_now.is_valid();
            let save_disabled = saving_now || invalid || scoring_now == scoring_saved();
            let save_label = if saving_now { "Saving..." } else { "Save" };
            rsx! {
                section { class: "md3-settings-section md3-settings-section-dialog",
                    p { class: "text-body-medium text-on-surface-variant",
                        "Weights are relative and order candidates. The minimum plus a 0.05 lead over the next candidate decides automatic links. Price deviations over 10% and impossible fees reject; pending and CoinJoin candidates need 0.05 more. Exact hashes bypass everything."
                    }
                    div { class: "md3-scoring-grid",
                        for (field, label, helper) in SCORING_FIELDS {
                            label { class: "md3-settings-field",
                                span { class: "text-body-small text-on-surface-variant",
                                    "{label}"
                                }
                                div { class: "md3-text-field",
                                    input {
                                        class: "md3-input",
                                        r#type: "number",
                                        min: if field == ScoringField::MinMatchScore { "0" } else { "" },
                                        max: if field == ScoringField::MinMatchScore { "1" } else { "" },
                                        step: if field == ScoringField::MinMatchScore { "0.001" } else { "0.01" },
                                        inputmode: if field == ScoringField::MinMatchScore { "decimal" } else { "" },
                                        aria_label: label,
                                        value: "{scoring_value(&scoring_now, field)}",
                                        aria_invalid: (!scoring_field_is_valid(&scoring_now, field)).to_string(),
                                        disabled: saving_now,
                                        oninput: move |event| {
                                            let Ok(value) = event.value().parse::<f64>() else {
                                                return;
                                            };
                                            let mut next = scoring();
                                            set_scoring_value(&mut next, field, value);
                                            scoring.set(next);
                                            save_error.set(None);
                                        },
                                    }
                                }
                                span { class: "text-body-small text-on-surface-variant",
                                    "{helper}"
                                }
                            }
                        }
                        div { class: "md3-settings-field",
                            span { class: "text-body-small text-on-surface-variant",
                                "Defaults"
                            }
                            button {
                                r#type: "button",
                                class: "md3-button-tonal md3-scoring-reset",
                                disabled: saving_now,
                                onclick: move |_| {
                                    scoring.set(OnChainLinkScoringSettings::default());
                                    save_error.set(None);
                                },
                                "Reset"
                            }
                            span { class: "text-body-small text-on-surface-variant",
                                "Restore the default settings, including the minimum match score."
                            }
                        }
                    }
                    if invalid {
                        p { class: "text-body-small md3-settings-error",
                            "Weights and the minimum match score must be within their allowed range and tolerances greater than zero. Correct the invalid values to enable Save."
                        }
                    }
                }
                if let Some(message) = save_error_now {
                    p {
                        class: "text-body-small md3-settings-error",
                        role: "alert",
                        "{message}"
                    }
                } else if saving_now {
                    p {
                        class: "text-body-small text-on-surface-variant",
                        role: "status",
                        aria_live: "polite",
                        "Saving on-chain linking settings…"
                    }
                }
                div { class: "md3-dialog-actions",
                    button {
                        r#type: "button",
                        class: "md3-button-text",
                        disabled: saving_now,
                        onclick: move |_| on_close.call(()),
                        "Cancel"
                    }
                    button {
                        r#type: "button",
                        class: "md3-button-filled",
                        disabled: save_disabled,
                        onclick: save,
                        "{save_label}"
                    }
                }
            }
        }
    };
    rsx! {
        Modal {
            title: "On-chain Linking".to_string(),
            title_id: "on-chain-linking-title".to_string(),
            class: "md3-on-chain-linking-dialog".to_string(),
            dismissible: !saving_now,
            on_close: move |_| on_close.call(()),
            {content}
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScoringField {
    MinMatchScore,
    AmountEvidenceWeight,
    TimestampProximityWeight,
    FlowTierWeight,
    CounterpartyTierWeight,
    AmountToleranceSats,
    TimestampToleranceHours,
}
const SCORING_FIELDS: [(ScoringField, &str, &str); 7] = [
    (
        ScoringField::MinMatchScore,
        "Minimum match score",
        "A candidate must score at least this much. 1.000 needs perfect core evidence; lower values link more. The best must also lead the next candidate by 0.05. Applies on the next import or reconcile.",
    ),
    (
        ScoringField::AmountEvidenceWeight,
        "Amount evidence weight",
        "How closely the ledger amount matches a specific output, fee-netted amount, aggregate, or net movement.",
    ),
    (
        ScoringField::TimestampProximityWeight,
        "Timestamp weight",
        "How close the block time is to the exchange timestamp.",
    ),
    (
        ScoringField::FlowTierWeight,
        "Flow weight",
        "Whether the candidate matches the expected withdrawal or deposit flow, including provider and wallet ownership.",
    ),
    (
        ScoringField::CounterpartyTierWeight,
        "Counterparty weight",
        "Exact counterparty address, with extra confidence when it is owned or already used for this type.",
    ),
    (
        ScoringField::AmountToleranceSats,
        "Amount tolerance sats",
        "Maximum satoshi difference used to grade amount similarity.",
    ),
    (
        ScoringField::TimestampToleranceHours,
        "Timestamp tolerance hours",
        "Time window where timestamp proximity contributes.",
    ),
];
fn scoring_value(settings: &OnChainLinkScoringSettings, field: ScoringField) -> f64 {
    match field {
        ScoringField::MinMatchScore => settings.min_match_score,
        ScoringField::AmountEvidenceWeight => settings.amount_evidence_weight,
        ScoringField::TimestampProximityWeight => settings.timestamp_proximity_weight,
        ScoringField::FlowTierWeight => settings.flow_tier_weight,
        ScoringField::CounterpartyTierWeight => settings.counterparty_tier_weight,
        ScoringField::AmountToleranceSats => settings.amount_tolerance_sats,
        ScoringField::TimestampToleranceHours => settings.timestamp_tolerance_hours,
    }
}
fn set_scoring_value(settings: &mut OnChainLinkScoringSettings, field: ScoringField, value: f64) {
    match field {
        ScoringField::MinMatchScore => settings.min_match_score = value,
        ScoringField::AmountEvidenceWeight => settings.amount_evidence_weight = value,
        ScoringField::TimestampProximityWeight => settings.timestamp_proximity_weight = value,
        ScoringField::FlowTierWeight => settings.flow_tier_weight = value,
        ScoringField::CounterpartyTierWeight => settings.counterparty_tier_weight = value,
        ScoringField::AmountToleranceSats => settings.amount_tolerance_sats = value,
        ScoringField::TimestampToleranceHours => settings.timestamp_tolerance_hours = value,
    }
}
/// Whether one scoring field is within the range the domain accepts, so the
/// input can expose `aria-invalid` while the user is editing.
fn scoring_field_is_valid(settings: &OnChainLinkScoringSettings, field: ScoringField) -> bool {
    let value = scoring_value(settings, field);
    match field {
        ScoringField::AmountToleranceSats | ScoringField::TimestampToleranceHours => {
            value.is_finite() && value > 0.0
        }
        ScoringField::MinMatchScore => value.is_finite() && (0.0..=1.0).contains(&value),
        _ => value.is_finite() && value >= 0.0,
    }
}
