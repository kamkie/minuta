use std::collections::BTreeSet;
use whatlang::Lang;

const MAX_CANDIDATES: usize = 128;

#[derive(Clone, serde::Serialize)]
pub struct Candidate {
    pub kind: String,
    pub value: String,
    pub count: u32,
    pub confident: bool,
}

#[derive(Default)]
pub struct Discovery {
    entries: Vec<Candidate>,
}

impl Discovery {
    /// One call per final transcript. Repetitions within a turn count once.
    #[cfg(test)]
    pub fn observe(&mut self, text: &str) {
        self.observe_with_language(text, None)
    }

    pub fn observe_with_language(&mut self, text: &str, detected: Option<&str>) {
        let text = &text[..text.floor_char_boundary(4096)];
        let mut terms = BTreeSet::new();
        let mut languages = BTreeSet::new();
        let mut short = String::new();
        for sentence in text.split(['.', '?', '!', ';', '\n', '。', '？', '！']) {
            let speech = extract_terms(sentence, &mut terms);
            if speech.chars().filter(|c| c.is_alphabetic()).count() >= 24 {
                languages.extend(language(&speech));
            } else {
                short.push_str(&speech);
            }
        }
        // A speaker may pause frequently, or switch languages between sentences.
        if languages.is_empty() && short.chars().filter(|c| c.is_alphabetic()).count() >= 24 {
            languages.extend(language(&short));
        }
        if let Some(raw) = detected.and_then(|tag| tag.split('-').next()) {
            match raw {
                "cmn" => {
                    languages.insert("zh");
                }
                "nb" => {
                    languages.insert("no");
                }
                code if (code.len() == 2 || code == "yue")
                    && code.bytes().all(|b| b.is_ascii_lowercase()) =>
                {
                    languages.insert(code);
                }
                _ => {}
            }
        }
        for code in languages {
            self.record("language", code.to_owned(), true);
        }
        for (term, known) in terms {
            self.record("term", term, known);
        }
        // Prefer repeated evidence, then recent observations for ties.
        self.entries.sort_by_key(|c| std::cmp::Reverse(c.count));
        self.entries.truncate(MAX_CANDIDATES);
    }

    fn record(&mut self, kind: &str, value: String, known: bool) {
        let count = self
            .entries
            .iter()
            .position(|c| c.kind == kind && c.value == value)
            .map_or(1, |i| self.entries.remove(i).count.saturating_add(1));
        self.entries.insert(
            0,
            Candidate {
                kind: kind.to_owned(),
                value,
                count,
                confident: known && count >= 2,
            },
        );
    }

    pub fn candidates(&self) -> Vec<Candidate> {
        self.entries.clone()
    }
}

fn language(text: &str) -> Option<&'static str> {
    let info = whatlang::detect(text).filter(|i| i.is_reliable())?;
    Some(match info.lang() {
        Lang::Pol => "pl",
        Lang::Eng => "en",
        Lang::Deu => "de",
        Lang::Fra => "fr",
        Lang::Spa => "es",
        Lang::Por => "pt",
        Lang::Ita => "it",
        Lang::Nld => "nl",
        Lang::Swe => "sv",
        Lang::Dan => "da",
        Lang::Nob => "no",
        Lang::Fin => "fi",
        Lang::Ces => "cs",
        Lang::Slk => "sk",
        Lang::Ukr => "uk",
        Lang::Rus => "ru",
        Lang::Bul => "bg",
        Lang::Hrv => "hr",
        Lang::Srp => "sr",
        Lang::Slv => "sl",
        Lang::Hun => "hu",
        Lang::Ron => "ro",
        Lang::Ell => "el",
        Lang::Tur => "tr",
        Lang::Est => "et",
        Lang::Lav => "lv",
        Lang::Lit => "lt",
        Lang::Ara => "ar",
        Lang::Heb => "he",
        Lang::Hin => "hi",
        Lang::Jpn => "ja",
        Lang::Kor => "ko",
        Lang::Cmn => "zh",
        Lang::Ind => "id",
        Lang::Vie => "vi",
        Lang::Tha => "th",
        _ => return None,
    })
}

// Use canonical spellings even when the transcription lowercases product names.
#[rustfmt::skip]
const PHRASES: &[&str] = &[
    "Argo CD", "Azure DevOps", "Azure Functions", "GitHub Actions", "GitLab CI",
    "Google Cloud", "Microsoft Teams", "Microsoft Azure", "Power BI", "SQL Server",
    "Service Bus", "Docker Compose", "Key Vault", "Spring Boot", "Apache Kafka",
    "Visual Studio", "VS Code", "Elastic Stack", "load balancer", "feature flag",
    "pull request", "merge request", "service mesh", "reverse proxy",
];
#[rustfmt::skip]
const TERMS: &[&str] = &[
    "Kubernetes", "K8s", "GitLab", "GitHub", "Bitbucket", "Jira", "Confluence",
    "Grafana", "Prometheus", "Terraform", "Ansible", "Docker", "Jenkins", "Kafka", "Redis",
    "PostgreSQL", "MySQL", "MongoDB", "Elasticsearch", "OpenSearch", "OpenTelemetry",
    "OpenAI", "ChatGPT", "Gemini", "Claude", "DevOps", "GitOps", "JavaScript", "TypeScript", "Python", "ReactJS",
    "OAuth", "OAuth2", "GraphQL", "gRPC", "WebSocket", "OpenAPI", "FastAPI", "Keycloak",
    "CI/CD", "SQL", "API", "SDK", "DNS", "HTTP", "HTTPS", "TLS", "VPN", "SSH", "JSON",
    "YAML", "JWT", "SSO", "MFA", "SAML", "OIDC", "AWS", "GCP", "AKS", "EKS", "GKE",
    "SRE", "SLA", "SLO", "UAT", "RBAC", "CDN", "CORS", "ORM", "ETL", "LLM", "VPC",
    "microservices", "webhook", "middleware", "rollback", "refactoring", "observability",
    "autoscaling", "namespace", "ingress", "ReplicaSet", "deployment", "pipeline",
];

pub fn dictionary_term(value: &str) -> bool {
    let words = value.split_whitespace().collect::<Vec<_>>();
    if words.is_empty() || words.len() > 3 || value.chars().count() > 64 {
        return false;
    }
    if TERMS
        .iter()
        .chain(PHRASES)
        .any(|s| s.eq_ignore_ascii_case(value))
        || value.eq_ignore_ascii_case("pyannote")
    {
        return true;
    }
    words.iter().all(|w| {
        w.chars().next().is_some_and(char::is_uppercase)
            && w.chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '.' | '/'))
            && w.len() >= 2
            || distinctive(w)
    })
}
#[test]
fn correction_dictionary_terms() {
    for t in [
        "pyannote",
        "Nvidia",
        "Terra",
        "Argo CD",
        "Albatross Towers",
        "gRPC",
    ] {
        assert!(dictionary_term(t));
    }
    for t in ["prompt od hintów", "Popraw te hinty", "spotkaniu", ""] {
        assert!(!dictionary_term(t));
    }
}

/// Keep product lists and acronyms out of the language detector.
fn extract_terms(sentence: &str, terms: &mut BTreeSet<(String, bool)>) -> String {
    let mut speech = String::new();
    let mut words = sentence
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .peekable();
    while let Some(word) = words.next() {
        if word.eq_ignore_ascii_case("argocd") {
            terms.insert(("Argo CD".to_owned(), true));
        } else if let Some(next) = words.peek()
            && let Some(&phrase) = PHRASES.iter().find(|p| {
                p.split_once(' ').is_some_and(|(a, b)| {
                    word.eq_ignore_ascii_case(a) && next.eq_ignore_ascii_case(b)
                })
            })
        {
            terms.insert((phrase.to_owned(), true));
            words.next();
        } else if let Some(&term) = TERMS.iter().find(|t| word.eq_ignore_ascii_case(t)) {
            terms.insert((term.to_owned(), true));
        } else if distinctive(word) {
            // Unfamiliar acronyms and CamelCase may also be people's names.
            terms.insert((word.to_owned(), false));
        } else {
            speech.push_str(word);
            speech.push(' ');
        }
    }
    speech
}

fn distinctive(word: &str) -> bool {
    let bytes = word.as_bytes();
    if !(3..=32).contains(&bytes.len()) || !bytes.iter().all(u8::is_ascii_alphanumeric) {
        return false;
    }
    let acronym = bytes.len() <= 8 && bytes.iter().all(u8::is_ascii_uppercase);
    let camel = bytes
        .windows(2)
        .any(|p| p[0].is_ascii_lowercase() && p[1].is_ascii_uppercase());
    acronym || camel
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_turns_can_use_provider_language_without_double_counting() {
        let mut d = Discovery::default();
        d.observe_with_language(
            "Wir besprechen die nächsten Schritte in unserer heutigen Sitzung.",
            Some("de-DE"),
        );
        assert_eq!(
            d.candidates()
                .iter()
                .find(|c| c.value == "de")
                .unwrap()
                .count,
            1
        );
        d.observe_with_language("Ja.", Some("de-DE"));
        assert!(
            d.candidates()
                .iter()
                .any(|c| c.value == "de" && c.confident)
        );
    }

    #[test]
    fn mixed_speech_counts_distinct_turns_and_normalizes_terms() {
        let mut d = Discovery::default();
        d.observe("Argo CD, Argo CD, gitlab i GitLab, Kubernetes, K8s oraz API.");
        assert_eq!(d.candidates().len(), 5);
        assert!(d.candidates().iter().all(|c| c.count == 1 && !c.confident));
        d.observe("Sprawdźmy ArgoCD, GitLab, kubernetes, k8s i API.");
        for term in ["Argo CD", "GitLab", "Kubernetes", "K8s", "API"] {
            assert!(
                d.candidates()
                    .iter()
                    .any(|c| c.kind == "term" && c.value == term && c.count == 2 && c.confident),
                "{term}"
            );
        }
    }

    #[test]
    fn ordinary_names_and_ambiguous_spelling_are_not_auto_added() {
        let mut d = Discovery::default();
        for _ in 0..3 {
            d.observe("Jan Kowalski, Anna, McDonald, XML, DataBridge.");
        }
        let candidates = d.candidates();
        assert!(candidates.iter().all(|c| !c.confident));
        assert!(candidates.iter().any(|c| c.value == "DataBridge"));
        assert!(candidates.iter().any(|c| c.value == "XML"));
        assert!(!candidates.iter().any(|c| c.value == "Kowalski"));
    }

    #[test]
    fn reliable_languages_across_sentence_switches() {
        let mut d = Discovery::default();
        for _ in 0..2 {
            d.observe("Musimy się zastanowić, czy możemy przełożyć nasze spotkanie na przyszły tydzień. We will discuss the remaining questions at the next meeting when everyone is here.");
            d.observe("Wir müssen heute darüber sprechen, wie wir die nächsten Schritte gemeinsam vorbereiten können.");
            d.observe("Nous allons discuter de cette question avec toute notre équipe pendant la réunion de demain.");
        }
        for code in ["pl", "en", "de", "fr"] {
            assert!(
                d.candidates().iter().any(|c| c.kind == "language"
                    && c.value == code
                    && c.count == 2
                    && c.confident),
                "{code}"
            );
        }
    }

    #[test]
    fn bounds_long_sessions_and_keeps_repeated_evidence() {
        let mut d = Discovery::default();
        d.observe("GitLab");
        d.observe("GitLab");
        for i in 0..MAX_CANDIDATES + 10 {
            d.observe(&format!("ExampleProject{i}"));
        }
        assert_eq!(d.candidates().len(), MAX_CANDIDATES);
        assert_eq!(d.candidates()[0].value, "GitLab");
    }
}
