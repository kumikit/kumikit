//! Questions on approvals (ADR 0047): the limits a provider's form must keep, and the
//! rules an answer must follow. Pure, so both are tested without a kernel.

use std::collections::HashSet;

use kumikit_protocol::model::{Decision, Question, QuestionAnswer};

use crate::error::{KernelError, KernelResult};

/// Most questions in one approval.
pub const MAX_QUESTIONS: usize = 8;
/// Most options in one question.
pub const MAX_OPTIONS: usize = 16;
/// Longest id, header, question, label, description or answer, in bytes.
pub const MAX_TEXT: usize = 4096;

fn invalid(message: impl Into<String>) -> KernelError {
    KernelError::InvalidParams(message.into())
}

fn text(what: &str, value: &str) -> KernelResult<()> {
    if value.len() > MAX_TEXT {
        return Err(invalid(format!("{what} is longer than {MAX_TEXT} bytes")));
    }
    Ok(())
}

fn required(what: &str, value: &str) -> KernelResult<()> {
    if value.trim().is_empty() {
        return Err(invalid(format!("{what} is empty")));
    }
    text(what, value)
}

/// Checks a provider's questions before they are shown: at most [`MAX_QUESTIONS`], unique
/// non-empty ids, a question text, unique non-empty option labels, and some way to answer
/// (an option or `allowOther`).
pub fn check_questions(questions: &[Question]) -> KernelResult<()> {
    if questions.len() > MAX_QUESTIONS {
        return Err(invalid(format!(
            "at most {MAX_QUESTIONS} questions in one approval"
        )));
    }
    let mut ids = HashSet::new();
    for q in questions {
        required("a question id", &q.id)?;
        if !ids.insert(q.id.as_str()) {
            return Err(invalid(format!("question id {} is repeated", q.id)));
        }
        required("a question", &q.question)?;
        if let Some(h) = &q.header {
            text("a question header", h)?;
        }
        if q.options.len() > MAX_OPTIONS {
            return Err(invalid(format!(
                "at most {MAX_OPTIONS} options in one question"
            )));
        }
        if q.options.is_empty() && !q.allow_other {
            return Err(invalid(format!(
                "question {} has no options and does not allow a written answer",
                q.id
            )));
        }
        let mut labels = HashSet::new();
        for o in &q.options {
            required("an option label", &o.label)?;
            if !labels.insert(o.label.as_str()) {
                return Err(invalid(format!(
                    "option {} is repeated in question {}",
                    o.label, q.id
                )));
            }
            if let Some(d) = &o.description {
                text("an option description", d)?;
            }
        }
    }
    Ok(())
}

/// Checks an answer to an approval with `questions` and returns the answers to record.
///
/// Without questions, answers are refused. With questions: `deny` declines and takes no
/// answers; `allow_always` is refused; `allow` needs exactly one answer per question, in
/// any order, each with at least one value. A single-select question takes one value. A
/// value must be one of the question's option labels unless the question allows a written
/// answer; with `multiSelect` at most one value may be written. Values are kept as sent.
pub fn check_answers(
    questions: &[Question],
    decision: Decision,
    answers: Option<Vec<QuestionAnswer>>,
) -> KernelResult<Option<Vec<QuestionAnswer>>> {
    if questions.is_empty() {
        if answers.is_some() {
            return Err(invalid("this approval has no questions to answer"));
        }
        return Ok(None);
    }
    match decision {
        Decision::AllowAlways => {
            return Err(invalid("questions cannot be answered with allow_always"));
        }
        Decision::Deny => {
            if answers.is_some() {
                return Err(invalid("a declined approval takes no answers"));
            }
            return Ok(None);
        }
        Decision::Allow => {}
    }
    let answers = answers.ok_or_else(|| invalid("answer every question to allow"))?;
    let mut seen = HashSet::new();
    for a in &answers {
        let q = questions
            .iter()
            .find(|q| q.id == a.question)
            .ok_or_else(|| invalid(format!("no question {}", a.question)))?;
        if !seen.insert(q.id.as_str()) {
            return Err(invalid(format!("question {} is answered twice", q.id)));
        }
        if a.values.is_empty() {
            return Err(invalid(format!("question {} has no answer", q.id)));
        }
        if !q.multi_select && a.values.len() > 1 {
            return Err(invalid(format!("question {} takes one answer", q.id)));
        }
        let mut written = 0;
        for v in &a.values {
            required("an answer", v)?;
            if !q.options.iter().any(|o| &o.label == v) {
                if !q.allow_other {
                    return Err(invalid(format!(
                        "{v} is not one of the options of question {}",
                        q.id
                    )));
                }
                written += 1;
            }
        }
        if written > 1 {
            return Err(invalid(format!(
                "question {} takes one written answer",
                q.id
            )));
        }
    }
    if let Some(q) = questions.iter().find(|q| !seen.contains(q.id.as_str())) {
        return Err(invalid(format!("question {} is not answered", q.id)));
    }
    Ok(Some(answers))
}

#[cfg(test)]
mod tests {
    use kumikit_protocol::model::QuestionOption;

    use super::*;

    fn q(id: &str, multi: bool, other: bool, labels: &[&str]) -> Question {
        Question {
            id: id.into(),
            header: None,
            question: format!("{id}?"),
            options: labels
                .iter()
                .map(|l| QuestionOption {
                    label: (*l).into(),
                    description: None,
                })
                .collect(),
            multi_select: multi,
            allow_other: other,
        }
    }

    fn a(id: &str, values: &[&str]) -> QuestionAnswer {
        QuestionAnswer {
            question: id.into(),
            values: values.iter().map(|v| (*v).into()).collect(),
        }
    }

    fn code(r: KernelResult<impl std::fmt::Debug>) -> String {
        format!("{:?}", r.unwrap_err().code())
    }

    #[test]
    fn well_formed_questions_pass() {
        check_questions(&[q("a", false, false, &["x", "y"]), q("b", true, true, &[])]).unwrap();
        check_questions(&[]).unwrap();
    }

    #[test]
    fn malformed_questions_are_refused() {
        let cases: Vec<Vec<Question>> = vec![
            (0..=MAX_QUESTIONS)
                .map(|i| q(&i.to_string(), false, true, &[]))
                .collect(),
            vec![q("a", false, true, &[]), q("a", false, true, &[])],
            vec![q(" ", false, true, &[])],
            vec![q("a", false, false, &[])],
            vec![q("a", false, false, &["x", "x"])],
            vec![q("a", false, false, &[""])],
            vec![Question {
                question: String::new(),
                ..q("a", false, true, &[])
            }],
            vec![Question {
                header: Some("h".repeat(MAX_TEXT + 1)),
                ..q("a", false, true, &[])
            }],
            vec![q(
                "a",
                false,
                false,
                &(0..=MAX_OPTIONS)
                    .map(|i| i.to_string())
                    .collect::<Vec<_>>()
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
            )],
        ];
        for (i, c) in cases.iter().enumerate() {
            assert_eq!(code(check_questions(c)), "InvalidParams", "case {i}");
        }
    }

    #[test]
    fn complete_answers_are_kept() {
        let qs = [
            q("a", false, false, &["x", "y"]),
            q("b", true, true, &["m", "n"]),
        ];
        let answers = vec![a("b", &["m", "n", "my own"]), a("a", &["y"])];
        let got = check_answers(&qs, Decision::Allow, Some(answers.clone())).unwrap();
        assert_eq!(got, Some(answers));
    }

    #[test]
    fn declining_takes_no_answers() {
        let qs = [q("a", false, false, &["x"])];
        assert_eq!(check_answers(&qs, Decision::Deny, None).unwrap(), None);
        assert_eq!(
            code(check_answers(
                &qs,
                Decision::Deny,
                Some(vec![a("a", &["x"])])
            )),
            "InvalidParams"
        );
    }

    #[test]
    fn plain_approvals_take_no_answers() {
        assert_eq!(check_answers(&[], Decision::Allow, None).unwrap(), None);
        assert_eq!(
            code(check_answers(&[], Decision::Allow, Some(vec![]))),
            "InvalidParams"
        );
    }

    #[test]
    fn wrong_answers_are_refused() {
        let qs = [
            q("a", false, false, &["x", "y"]),
            q("b", true, true, &["m"]),
        ];
        let ok_b = a("b", &["m"]);
        let cases = [
            (
                Decision::AllowAlways,
                Some(vec![a("a", &["x"]), ok_b.clone()]),
            ),
            (Decision::Allow, None),
            (Decision::Allow, Some(vec![a("a", &["x"])])),
            (
                Decision::Allow,
                Some(vec![a("a", &["x"]), a("a", &["y"]), ok_b.clone()]),
            ),
            (
                Decision::Allow,
                Some(vec![a("a", &["x", "y"]), ok_b.clone()]),
            ),
            (Decision::Allow, Some(vec![a("a", &["z"]), ok_b.clone()])),
            (Decision::Allow, Some(vec![a("a", &[]), ok_b.clone()])),
            (
                Decision::Allow,
                Some(vec![a("a", &["x"]), a("b", &["one", "two"])]),
            ),
            (Decision::Allow, Some(vec![a("a", &["x"]), a("b", &[" "])])),
            (
                Decision::Allow,
                Some(vec![a("a", &["x"]), ok_b, a("c", &["x"])]),
            ),
        ];
        for (i, (d, ans)) in cases.into_iter().enumerate() {
            assert_eq!(
                code(check_answers(&qs, d, ans)),
                "InvalidParams",
                "case {i}"
            );
        }
    }
}
