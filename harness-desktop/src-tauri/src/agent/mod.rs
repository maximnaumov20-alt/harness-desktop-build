//! Deterministic first-stage routing for the local dual-model agent.
//!
//! This module does not perform diagnosis or treatment. It only selects the
//! medical reference route when a request clearly concerns medical material.

use serde::{Deserialize, Serialize};

/// The model family selected for a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelTarget {
    Gemma,
    MedGemma,
}

/// A routing result suitable for the UI and later model-manager integration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteDecision {
    pub primary: ModelTarget,
    pub reason: String,
    pub medical_safety_notice: bool,
}

/// Conservative notice appended to MedGemma's system context.
pub const MEDICAL_SAFETY_INSTRUCTION: &str = "Provide informational explanations only. Do not diagnose, prescribe, recommend changing medication, or replace a qualified healthcare professional. Clearly state uncertainty and encourage the user to discuss personal medical decisions with a clinician.";

const MEDICAL_TERMS: &[&str] = &[
    "medgemma",
    "medical",
    "medicine",
    "medication",
    "health",
    "patient",
    "doctor",
    "hospital",
    "clinic",
    "symptom",
    "symptoms",
    "diagnosis",
    "diagnostic",
    "blood test",
    "lab result",
    "laboratory result",
    "medical record",
    "medical report",
    "prescription",
    "dosage",
    "drug interaction",
    "медицин",
    "здоров",
    "болезн",
    "пациент",
    "диабет",
    "инсулин",
    "сердц",
    "симптом",
    "диагноз",
    "анализ крови",
    "анализ мочи",
    "лаборатор",
    "результат анализ",
    "медицинск",
    "лекарств",
    "препарат",
    "дозиров",
    "побочн",
    "врач",
    "давление",
    "температур",
    "мрт",
    "кт",
    "узи",
    "рентген",
    "гемоглобин",
    "глюкоз",
    "холестерин",
    "кашель",
    "кашл",
    "тошнот",
    "сып",
    "аллерг",
    "пульс",
    "дыхани",
    "инфекц",
    "воспален",
    "вакцин",
    "беремен",
    "терап",
    "медсестр",
    "симптомат",
    "cough",
    "nausea",
    "rash",
    "allergy",
    "allergic",
    "infection",
    "inflammation",
    "bloodwork",
    "diabetes",
    "diabetic",
];

/// Routes a conversation using both the current prompt and prior message content.
///
/// Medical material in earlier turns is considered sensitive context too. This
/// prevents a harmless-looking follow-up from sending medical history to Gemma.
pub fn route_conversation<'a>(
    prompt: &str,
    history: impl IntoIterator<Item = &'a str>,
) -> RouteDecision {
    let mut combined = String::with_capacity(prompt.len());
    combined.push_str(prompt);
    for message in history {
        combined.push('\n');
        combined.push_str(message);
    }
    route_request(&combined)
}

/// Routes clear medical requests to MedGemma; all other requests go to Gemma.
///
/// Matching is intentionally conservative and deterministic. Ambiguous
/// requests remain on Gemma rather than silently treating general text as
/// medical advice. Callers may let the user override the selected model.
pub fn route_request(request: &str) -> RouteDecision {
    let normalized = request.to_lowercase();
    let is_medical = MEDICAL_TERMS.iter().any(|term| {
        if matches!(*term, "мрт" | "кт" | "узи") {
            normalized
                .split(|character: char| !character.is_alphanumeric())
                .any(|token| token == *term)
        } else {
            normalized.contains(term)
        }
    });

    if is_medical {
        RouteDecision {
            primary: ModelTarget::MedGemma,
            reason: "Запрос содержит медицинскую тематику".to_string(),
            medical_safety_notice: true,
        }
    } else {
        RouteDecision {
            primary: ModelTarget::Gemma,
            reason: "Обычный запрос общего назначения".to_string(),
            medical_safety_notice: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{route_conversation, route_request, ModelTarget, MEDICAL_SAFETY_INSTRUCTION};

    #[test]
    fn routes_russian_lab_results_to_medgemma() {
        let decision = route_request("Объясни результаты анализа крови и гемоглобин");
        assert_eq!(decision.primary, ModelTarget::MedGemma);
        assert!(decision.medical_safety_notice);
    }

    #[test]
    fn routes_english_medical_records_to_medgemma() {
        let decision = route_request("Summarize this medical record");
        assert_eq!(decision.primary, ModelTarget::MedGemma);
        assert!(decision.medical_safety_notice);
    }

    #[test]
    fn routes_general_programming_to_gemma() {
        let decision = route_request("Напиши Rust функцию для сортировки списка");
        assert_eq!(decision.primary, ModelTarget::Gemma);
        assert!(!decision.medical_safety_notice);
    }

    #[test]
    fn routes_common_symptom_questions_to_medgemma() {
        for request in [
            "Что делать при кашле?",
            "У меня появилась сыпь",
            "Explain this persistent cough",
            "Can you explain an allergic reaction?",
        ] {
            let decision = route_request(request);
            assert_eq!(decision.primary, ModelTarget::MedGemma, "{request}");
            assert!(decision.medical_safety_notice);
        }
    }

    #[test]
    fn keeps_unrelated_questions_on_gemma() {
        let decision = route_request("Как настроить тему редактора кода?");
        assert_eq!(decision.primary, ModelTarget::Gemma);
        assert!(!decision.medical_safety_notice);
    }

    #[test]
    fn routes_general_follow_up_to_medgemma_when_history_contains_medical_context() {
        let history = ["Please remember these lab results: hemoglobin 10.2 g/dL"];
        let decision = route_conversation("Can you summarize the earlier information?", history);
        assert_eq!(decision.primary, ModelTarget::MedGemma);
        assert!(decision.medical_safety_notice);
    }

    #[test]
    fn keeps_general_conversation_on_gemma_when_history_is_nonmedical() {
        let history = ["We are building a Rust desktop application."];
        let decision = route_conversation("Explain the module structure", history);
        assert_eq!(decision.primary, ModelTarget::Gemma);
        assert!(!decision.medical_safety_notice);
    }

    #[test]
    fn medical_instruction_sets_safe_scope() {
        assert!(MEDICAL_SAFETY_INSTRUCTION.contains("Do not diagnose"));
        assert!(MEDICAL_SAFETY_INSTRUCTION.contains("Do not"));
    }
}
