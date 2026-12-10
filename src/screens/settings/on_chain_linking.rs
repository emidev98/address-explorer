//! Exchange settings: reconciliation behavior and on-chain linking.
use crate::api::settings::{get_on_chain_link_scoring_api, save_on_chain_link_scoring_api};
use crate::components::{use_toast, PageHeader, Toast};
use crate::domain::exchange::OnChainLinkScoringSettings;
use dioxus::prelude::*;
/// Exchange settings: weights, minimum, and tolerances for on-chain linking.
#[component]
pub fn SettingsOnChainLinking() -> Element {
    let mut toast = use_toast();
    let mut scoring = use_signal(OnChainLinkScoringSettings::default);
    let mut scoring_saved = use_signal(OnChainLinkScoringSettings::default);
    let scoring_saving = use_signal(|| false);
    let _load_on_chain_link_scoring = use_resource(move || async move {
        match get_on_chain_link_scoring_api().await {
            Ok(settings) => {
                scoring_saved.set(settings.clone());
                scoring.set(settings);
            }
            Err(error) => {
                toast.error(format!("Could not load on-chain linking settings: {error}"));
            }
        }
    });
    rsx! {
        PageHeader { title: "On-chain Linking".to_string() }
        section { class: "md3-settings-section",
            div {
                h3 { class: "text-title-medium leading-title-medium text-on-surface",
                    "On-chain Linking"
                }
                p { class: "text-body-medium text-on-surface-variant",
                    "Weights are relative and order candidates. The minimum plus a 0.05 lead over the next candidate decides automatic links. Price deviations over 10% and impossible fees reject; pending and CoinJoin candidates need 0.05 more. Exact hashes bypass everything."
                }
            }
            div { class: "md3-scoring-grid",
                for (field, label, helper) in SCORING_FIELDS {
                    label { class: "md3-settings-field",
                        span { class: "text-body-small text-on-surface-variant", "{label}" }
                        div { class: "md3-text-field",
                            input {
                                class: "md3-input",
                                r#type: "number",
                                min: if field == ScoringField::MinMatchScore { "0" } else { "" },
                                max: if field == ScoringField::MinMatchScore { "1" } else { "" },
                                step: if field == ScoringField::MinMatchScore { "0.001" } else { "0.01" },
                                inputmode: if field == ScoringField::MinMatchScore { "decimal" } else { "" },
                                aria_label: label,
                                value: "{scoring_value(&scoring(), field)}",
                                aria_invalid: (!scoring_field_is_valid(&scoring(), field)).to_string(),
                                oninput: move |event| {
                                    let Ok(value) = event.value().parse::<f64>() else {
                                        return;
                                    };
                                    let mut next = scoring();
                                    set_scoring_value(&mut next, field, value);
                                    queue_scoring_save(
                                        scoring,
                                        scoring_saved,
                                        scoring_saving,
                                        toast,
                                        next,
                                        "On-chain linking settings saved.",
                                    );
                                },
                            }
                        }
                        span { class: "text-body-small text-on-surface-variant", "{helper}" }
                    }
                }
                div { class: "md3-settings-field",
                    span { class: "text-body-small text-on-surface-variant", "Defaults" }
                    button {
                        r#type: "button",
                        class: "md3-button-tonal md3-scoring-reset",
                        onclick: move |_| {
                            queue_scoring_save(
                                scoring,
                                scoring_saved,
                                scoring_saving,
                                toast,
                                OnChainLinkScoringSettings::default(),
                                "On-chain linking settings reset.",
                            );
                        },
                        "Reset"
                    }
                    span { class: "text-body-small text-on-surface-variant",
                        "Restore the default settings, including the minimum match score."
                    }
                }
            }
            if !scoring().is_valid() {
                p { class: "text-body-small md3-settings-error",
                    "Weights and the minimum match score must be within their allowed range and tolerances greater than zero. Changes are saved automatically once every value is valid."
                }
            }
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
/// Persist valid on-chain scoring changes automatically. The grid has no save
/// button: each valid edit is written, while invalid values stay in the form
/// so the user can finish editing. A single saver runs at a time; edits made
/// while a write is in flight are coalesced into one follow-up request, so the
/// last edit stays authoritative and writes cannot complete out of order. If a
/// write fails, the last persisted values are restored.
fn queue_scoring_save(
    mut scoring: Signal<OnChainLinkScoringSettings>,
    mut saved: Signal<OnChainLinkScoringSettings>,
    mut saving: Signal<bool>,
    mut toast: Toast,
    next: OnChainLinkScoringSettings,
    success_message: &'static str,
) {
    scoring.set(next);
    if !scoring().is_valid() || scoring() == saved() {
        return;
    }
    if *saving.read() {
        return;
    }
    saving.set(true);
    spawn(async move {
        let mut wrote = false;
        loop {
            let next = scoring();
            if !next.is_valid() || next == saved() {
                break;
            }
            match save_on_chain_link_scoring_api(next.clone()).await {
                Ok(stored) => {
                    saved.set(stored.clone());
                    if scoring() == next {
                        scoring.set(stored);
                    }
                    wrote = true;
                }
                Err(error) => {
                    scoring.set(saved());
                    toast
                        .error(
                            format!(
                                "Could not save on-chain linking settings: {error}. The previous values were restored.",
                            ),
                        );
                    saving.set(false);
                    return;
                }
            }
        }
        saving.set(false);
        if wrote {
            toast.success(success_message);
        }
    });
}
