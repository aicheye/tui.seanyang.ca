//! Owned data models, deserialized from the website's JSON.
//!
//! serde ignores fields that are not declared here, so the TUI only
//! declares what it renders.

use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
pub struct Job {
    pub title: String,
    pub company: String,
    pub description: String,
    pub website: String,
    pub location: String,
    pub technologies: Vec<String>,
    pub dates: Vec<String>,
    pub current: bool,
    #[serde(default)]
    pub logo: Option<String>,
    #[serde(default)]
    pub details: Option<Blurb>,
    #[serde(default)]
    pub media: Option<String>,
    #[serde(default)]
    pub pages: Vec<Page>,
}

/// Text stored either whole or one sentence per line.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum Blurb {
    Text(String),
    Lines(Vec<String>),
}

impl Blurb {
    pub fn join(&self) -> String {
        match self {
            Self::Text(t) => t.clone(),
            Self::Lines(l) => l.join(" "),
        }
    }
}

/// One page of an entry's dialog.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Page {
    #[serde(default)]
    pub media: Option<String>,
    #[serde(default)]
    pub caption: Option<String>,
    #[serde(default)]
    pub text: Option<Blurb>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Project {
    pub title: String,
    pub description: String,
    pub technologies: Vec<String>,
    #[serde(default)]
    pub github: Option<String>,
    #[serde(default)]
    pub details: Option<Blurb>,
    #[serde(default)]
    pub media: Option<String>,
    #[serde(default)]
    pub pages: Vec<Page>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Quote {
    pub text: String,
    pub author: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Social {
    pub label: String,
    pub url: String,
}

/// Shape of `socials.json`: the primary email plus the social links.
#[derive(Clone, Debug, Deserialize)]
pub struct SocialsDoc {
    #[serde(rename = "primaryEmail")]
    pub primary_email: PrimaryEmail,
    pub socials: Vec<Social>,
}

/// Shape of `adjectives.json`: the header's current location plus the
/// tagline adjectives.
#[derive(Clone, Debug, Deserialize)]
pub struct AdjectivesDoc {
    /// Current city, shown beside the name, e.g. `Toronto, ON`.
    pub location: String,
    pub adjectives: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PrimaryEmail {
    /// Bare address shown in the TUI, e.g. `sean@seanyang.ca`.
    pub label: String,
    pub url: String,
}

/// A complete, consistent set of site content.
#[derive(Clone, Debug)]
pub struct SiteData {
    pub adjectives: Vec<String>,
    pub jobs: Vec<Job>,
    pub projects: Vec<Project>,
    pub quotes: Vec<Quote>,
    pub socials: Vec<Social>,
    pub primary_email: PrimaryEmail,
    pub location: String,
}
