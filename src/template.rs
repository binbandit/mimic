use anyhow::{Context, Result};
use handlebars::{Handlebars, handlebars_helper};
use serde_json::{Value, json};
use std::cell::OnceCell;
use std::collections::HashMap;
use std::path::Path;

handlebars_helper!(includes: |array: Vec<Value>, value: Value| {
    array.iter().any(|v| v == &value)
});

#[derive(Debug, Clone)]
pub struct HostContext {
    pub name: String,
    pub roles: Vec<String>,
}

pub fn render_template(template: &str, variables: &HashMap<String, String>) -> Result<String> {
    let host_context = HostContext {
        name: "default".to_string(),
        roles: vec![],
    };
    render_template_with_host(template, variables, &host_context)
}

pub fn render_template_with_host(
    template: &str,
    variables: &HashMap<String, String>,
    host_context: &HostContext,
) -> Result<String> {
    TemplateRenderer::new(variables, host_context).render(template)
}

/// One consistent host, system and Keychain snapshot per command. A command
/// that never renders a template never initializes the engine.
pub(crate) struct TemplateRenderer<'a> {
    variables: &'a HashMap<String, String>,
    host: &'a HostContext,
    engine: OnceCell<(Handlebars<'static>, handlebars::Context)>,
}

impl<'a> TemplateRenderer<'a> {
    pub(crate) fn new(variables: &'a HashMap<String, String>, host: &'a HostContext) -> Self {
        Self {
            variables,
            host,
            engine: OnceCell::new(),
        }
    }

    fn render(&self, template: &str) -> Result<String> {
        let (handlebars, context) = self.engine.get_or_init(|| {
            let mut handlebars = Handlebars::new();
            handlebars.set_strict_mode(true);
            // Shell and TOML values must survive rendering verbatim.
            handlebars.register_escape_fn(handlebars::no_escape);

            handlebars.register_helper("includes", Box::new(includes));

            let secrets = crate::secrets::get_all_secrets();

            let context = json!({
                "variables": self.variables,
                "host": {
                    "name": self.host.name,
                    "roles": self.host.roles,
                },
                "system": {
                    "hostname": whoami::hostname().unwrap_or_else(|_| "unknown".to_string()),
                    "username": whoami::username().unwrap_or_else(|_| "unknown".to_string()),
                    "os": std::env::consts::OS,
                    "arch": std::env::consts::ARCH,
                },
                "secrets": secrets,
            });

            (handlebars, context.into())
        });
        handlebars
            .render_template_with_context(template, context)
            .map_err(|e| anyhow::anyhow!("Template rendering failed: {}", e))
    }

    pub(crate) fn render_file(&self, source: &Path) -> Result<String> {
        let content = std::fs::read_to_string(source)
            .with_context(|| format!("Failed to read template: {}", source.display()))?;
        self.render(&content)
            .with_context(|| format!("Template rendering failed for: {}", source.display()))
    }
}

pub fn render_file(
    source_path: &Path,
    variables: &HashMap<String, String>,
    host_context: &HostContext,
) -> Result<String> {
    TemplateRenderer::new(variables, host_context).render_file(source_path)
}
