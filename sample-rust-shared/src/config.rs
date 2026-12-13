use std::path::Path;

use hamsrs::hams::config::HamsConfig;
use serde::Deserialize;

use figment::{
    Figment,
    providers::{Format, Yaml},
};

#[derive(Debug, Deserialize, Clone)]
pub struct WebServiceConfig {
    pub prefix: String,
}

#[derive(Debug, Deserialize, Clone)]
pub struct Config {
    pub webservice: WebServiceConfig,
    #[serde(default)]
    pub hams: HamsConfig,
}

impl Config {
    // Note the `nested` option on both `file` providers. This makes each
    // top-level dictionary act as a profile.
    pub fn figment<P: AsRef<Path>>(path: P) -> Figment {
        Figment::new().merge(Yaml::file(path))
    }
}
