// Copyright 2026 Google LLC
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.
//
// SPDX-License-Identifier: Apache-2.0

//! Main Dotprompt class for template management and rendering.
//!
//! This module provides the core `Dotprompt` struct which manages template
//! compilation, rendering, and metadata resolution.

use crate::error::{DotpromptError, Result};
use crate::helpers::{register_builtin_helpers, register_marker_helpers};
use crate::markers::MarkerNonce;
use crate::parse::{parse_document, to_messages};
use crate::types::{
    DataArgument, JsonSchema, ParsedPrompt, PartialResolver, PromptFunction, PromptMetadata,
    RenderedPrompt, SchemaResolver, ToolDefinition, ToolResolver,
};
use handlebars::{
    Context, Handlebars, HelperDef, RenderContext, RenderError, Renderable, Template,
};
use std::collections::{HashMap, HashSet};

/// Options for configuring a Dotprompt instance.
#[derive(Default)]
pub struct DotpromptOptions {
    /// Default model to use if none specified.
    pub default_model: Option<String>,

    /// Model-specific configurations.
    pub model_configs: Option<HashMap<String, serde_json::Value>>,

    /// Pre-registered helpers.
    ///
    /// A helper named `role`, `history`, `section` or `media` replaces the
    /// builtin; see [`Dotprompt::define_helper`] for what that implies.
    pub helpers: Option<HashMap<String, Box<dyn HelperDef + Send + Sync>>>,

    /// Pre-registered partials.
    pub partials: Option<HashMap<String, String>>,

    /// Pre-registered tools.
    pub tools: Option<HashMap<String, ToolDefinition>>,

    /// Pre-registered schemas.
    pub schemas: Option<HashMap<String, JsonSchema>>,

    /// Tool resolver for dynamic tool lookup.
    pub tool_resolver: Option<Box<dyn ToolResolver>>,

    /// Schema resolver for dynamic schema lookup.
    pub schema_resolver: Option<Box<dyn SchemaResolver>>,

    /// Partial resolver for dynamic partial lookup.
    pub partial_resolver: Option<Box<dyn PartialResolver>>,
}

/// The main Dotprompt class for template management.
///
/// This struct provides methods for parsing, compiling, and rendering
/// prompt templates with Handlebars and YAML frontmatter.
///
/// # Example
///
/// ```no_run
/// use dotprompt::{Dotprompt, DataArgument};
///
/// # fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let dotprompt = Dotprompt::new(None);
/// let template = r#"---
/// model: gemini-flash-latest
/// ---
/// Hello {{name}}!"#;
///
/// let mut data = DataArgument::default();
/// data.input = Some(serde_json::json!({"name": "World"}));
///
/// # Ok(())
/// # }
/// ```
impl std::fmt::Debug for DotpromptOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DotpromptOptions")
            .field("default_model", &self.default_model)
            .field("model_configs", &self.model_configs)
            .field("helpers", &"<helpers>")
            .field("partials", &self.partials)
            .field("tools", &self.tools)
            .field("schemas", &self.schemas)
            .field(
                "tool_resolver",
                &self.tool_resolver.as_ref().map(|_| "<resolver>"),
            )
            .field(
                "schema_resolver",
                &self.schema_resolver.as_ref().map(|_| "<resolver>"),
            )
            .field(
                "partial_resolver",
                &self.partial_resolver.as_ref().map(|_| "<resolver>"),
            )
            .finish()
    }
}

/// The main Dotprompt class for template management.
///
/// This struct provides methods for parsing, compiling, and rendering
/// prompt templates with Handlebars and YAML frontmatter.
#[allow(dead_code)] // Fields will be used in future functionality
pub struct Dotprompt {
    handlebars: Handlebars<'static>,
    /// Names of helpers registered by the user. Marker helpers with these
    /// names are not bound per render, so the user's helper wins.
    user_helpers: HashSet<String>,
    default_model: Option<String>,
    model_configs: HashMap<String, serde_json::Value>,
    tools: HashMap<String, ToolDefinition>,
    schemas: HashMap<String, JsonSchema>,
    tool_resolver: Option<Box<dyn ToolResolver>>,
    schema_resolver: Option<Box<dyn SchemaResolver>>,
    partial_resolver: Option<Box<dyn PartialResolver>>,
}

impl std::fmt::Debug for Dotprompt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dotprompt")
            .field("handlebars", &"<handlebars>")
            .field("user_helpers", &self.user_helpers)
            .field("default_model", &self.default_model)
            .field("model_configs", &self.model_configs)
            .field("tools", &self.tools)
            .field("schemas", &self.schemas)
            .field(
                "tool_resolver",
                &self.tool_resolver.as_ref().map(|_| "<resolver>"),
            )
            .field(
                "schema_resolver",
                &self.schema_resolver.as_ref().map(|_| "<resolver>"),
            )
            .field(
                "partial_resolver",
                &self.partial_resolver.as_ref().map(|_| "<resolver>"),
            )
            .finish()
    }
}

impl Dotprompt {
    /// Creates a new Dotprompt instance.
    ///
    /// # Arguments
    ///
    /// * `options` - Optional configuration options
    ///
    /// # Returns
    ///
    /// Returns a new `Dotprompt` instance.
    pub fn new(options: Option<DotpromptOptions>) -> Self {
        let mut handlebars = Handlebars::new();
        handlebars.set_strict_mode(false);
        // Disable HTML escaping to match JS behavior
        handlebars.register_escape_fn(handlebars::no_escape);

        // Register built-in helpers
        register_builtin_helpers(&mut handlebars);

        let opts = options.unwrap_or_default();

        // Register custom helpers
        let mut user_helpers = HashSet::new();
        if let Some(helpers) = opts.helpers {
            for (name, helper) in helpers {
                handlebars.register_helper(&name, helper);
                user_helpers.insert(name);
            }
        }

        // Register partials
        if let Some(partials) = opts.partials {
            for (name, source) in partials {
                let _ = handlebars.register_template_string(&name, source);
            }
        }

        Self {
            handlebars,
            user_helpers,
            default_model: opts.default_model,
            model_configs: opts.model_configs.unwrap_or_default(),
            tools: opts.tools.unwrap_or_default(),
            schemas: opts.schemas.unwrap_or_default(),
            tool_resolver: opts.tool_resolver,
            schema_resolver: opts.schema_resolver,
            partial_resolver: opts.partial_resolver,
        }
    }

    /// Registers a helper function.
    ///
    /// Registering `role`, `history`, `section` or `media` replaces the
    /// builtin marker helper, and the override takes full responsibility for
    /// its output. That output is not bound to the per-render nonce, so any
    /// marker it writes (for example `<<<dotprompt:role:system>>>`) is kept as
    /// plain text rather than turned into a role, media part, etc.
    ///
    /// # Arguments
    ///
    /// * `name` - Name of the helper
    /// * `helper` - The helper implementation
    ///
    /// # Returns
    ///
    /// Returns a mutable reference to self for chaining.
    pub fn define_helper(
        &mut self,
        name: impl Into<String>,
        helper: Box<dyn HelperDef + Send + Sync>,
    ) -> &mut Self {
        let name = name.into();
        self.handlebars.register_helper(&name, helper);
        self.user_helpers.insert(name);
        self
    }

    /// Registers a partial template.
    ///
    /// # Arguments
    ///
    /// * `name` - Name of the partial
    /// * `source` - Template source for the partial
    ///
    /// # Returns
    ///
    /// Returns a mutable reference to self for chaining.
    ///
    /// # Errors
    ///
    /// Returns error if template compilation fails.
    pub fn define_partial(
        &mut self,
        name: impl Into<String>,
        source: impl Into<String>,
    ) -> Result<&mut Self> {
        self.handlebars
            .register_template_string(&name.into(), source.into())
            .map_err(|e| DotpromptError::CompilationError(e.to_string()))?;
        Ok(self)
    }

    /// Registers a tool definition.
    ///
    /// # Arguments
    ///
    /// * `def` - The tool definition
    ///
    /// # Returns
    ///
    /// Returns a mutable reference to self for chaining.
    pub fn define_tool(&mut self, def: ToolDefinition) -> &mut Self {
        self.tools.insert(def.name.clone(), def);
        self
    }

    /// Parses a prompt template.
    ///
    /// # Arguments
    ///
    /// * `source` - The template source with frontmatter
    ///
    /// # Returns
    ///
    /// Returns a `ParsedPrompt` with metadata and template.
    ///
    /// # Errors
    ///
    /// Returns error if parsing fails.
    pub fn parse<M>(&self, source: impl AsRef<str>) -> Result<ParsedPrompt<M>>
    where
        M: serde::de::DeserializeOwned + Default,
    {
        parse_document(source.as_ref())
    }

    /// Renders a prompt template.
    ///
    /// # Arguments
    ///
    /// * `source` - The template source
    /// * `data` - Data for rendering
    /// * `options` - Additional metadata options
    ///
    /// # Returns
    ///
    /// Returns a `RenderedPrompt` with messages.
    ///
    /// # Errors
    ///
    /// Returns error if rendering fails.
    pub fn render<V, M>(
        &self,
        source: impl AsRef<str>,
        data: &DataArgument<V>,
        options: Option<PromptMetadata<M>>,
    ) -> Result<RenderedPrompt<M>>
    where
        V: serde::Serialize + Default + Clone,
        M: serde::de::DeserializeOwned + Default + Clone,
    {
        // Delegate to sync implementation
        self.render_sync(source, data, options)
    }

    /// Renders a prompt template synchronously.
    ///
    /// This is the synchronous version of `render`. Use this when you don't need
    /// async resolution of tools, schemas, or partials.
    ///
    /// # Arguments
    ///
    /// * `source` - The template source
    /// * `data` - Data for rendering
    /// * `options` - Additional metadata options
    ///
    /// # Returns
    ///
    /// Returns a `RenderedPrompt` with messages.
    ///
    /// # Errors
    ///
    /// Returns error if rendering fails.
    pub fn render_sync<V, M>(
        &self,
        source: impl AsRef<str>,
        data: &DataArgument<V>,
        _options: Option<PromptMetadata<M>>,
    ) -> Result<RenderedPrompt<M>>
    where
        V: serde::Serialize + Default + Clone,
        M: serde::de::DeserializeOwned + Default + Clone,
    {
        let parsed: ParsedPrompt<M> = self.parse(source.as_ref())?;

        // Build render context from input
        let mut render_context = data.input.as_ref().map_or_else(
            || serde_json::Value::Object(serde_json::Map::new()),
            |input| {
                serde_json::to_value(input)
                    .unwrap_or_else(|_| serde_json::Value::Object(serde_json::Map::new()))
            },
        );

        // Add all context variables as @-prefixed variables
        // Each key in context becomes accessible as @key in templates
        // e.g., context: {state: {...}, auth: {...}} creates @state and @auth
        let mut template_to_render = parsed.template.clone();
        if let (serde_json::Value::Object(map), Some(context)) =
            (&mut render_context, &data.context)
        {
            for (key, value) in context {
                // Use __ctx_{key} as workaround since Handlebars treats @ as private data prefix
                let internal_key = format!("__ctx_{key}");
                map.insert(internal_key, value.clone());

                // Replace all occurrences of @{key} with __ctx_{key} in template
                template_to_render = template_to_render
                    .replace(&format!("{{{{@{key}."), &format!("{{{{__{key}."))
                    .replace(&format!("{{{{ @{key}."), &format!("{{{{ __{key}."));

                // Also handle shortcut for just the key (e.g., {{@isAdmin}})
                template_to_render = template_to_render
                    .replace(&format!("{{{{@{key}}}}}"), &format!("{{{{__{key}}}}}"))
                    .replace(&format!("{{{{ @{key} }}}}"), &format!("{{{{ __{key} }}}}"));

                // Insert with __ prefix for template access
                map.insert(format!("__{key}"), value.clone());
            }
        }

        // Fresh per render so user-supplied values can't forge role/media/etc.
        // markers in the rendered string; see `crate::markers`.
        let nonce = MarkerNonce::generate()?;

        // Render template
        let rendered_string = self
            .render_with_nonce(&template_to_render, &render_context, &nonce)
            .map_err(|e| DotpromptError::RenderError(e.to_string()))?;

        // Convert to messages (passing data for history)
        let messages = to_messages(&rendered_string, &nonce, Some(data));

        Ok(RenderedPrompt {
            metadata: parsed.metadata,
            messages,
        })
    }

    /// Renders `template` with the marker helpers bound to `nonce`.
    ///
    /// This mirrors `Handlebars::render_template`, except that it owns the
    /// `RenderContext` so the nonce can be bound as local helpers. Keeping the
    /// nonce out of the template data means `{{json this}}` and `#each this`
    /// don't see it and input/context can't override it. Registry options that
    /// `render_template` would forward (`prevent_indent`, `dev_mode`,
    /// `recursive_lookup`) are never enabled on this private registry.
    /// Marker helpers the user overrode are left to the registry.
    fn render_with_nonce(
        &self,
        template: &str,
        data: &serde_json::Value,
        nonce: &MarkerNonce,
    ) -> std::result::Result<String, RenderError> {
        let template = Template::compile(template).map_err(RenderError::from)?;
        let ctx = Context::wraps(data)?;
        let mut rc = RenderContext::new(None);
        register_marker_helpers(&mut rc, nonce, &self.user_helpers);
        template.renders(&self.handlebars, &ctx, &mut rc)
    }

    /// Registers a schema definition.
    ///
    /// # Arguments
    ///
    /// * `name` - Name of the schema
    /// * `schema` - The JSON Schema definition
    ///
    /// # Returns
    ///
    /// Returns a mutable reference to self for chaining.
    pub fn define_schema(&mut self, name: impl Into<String>, schema: JsonSchema) -> &mut Self {
        self.schemas.insert(name.into(), schema);
        self
    }

    /// Compiles a template into a reusable prompt function.
    ///
    /// # Arguments
    ///
    /// * `source` - The template source or parsed prompt
    /// * `additional_metadata` - Optional additional metadata
    ///
    /// # Returns
    ///
    /// Returns a `PromptFunction` that can be used to render the template.
    ///
    /// # Errors
    ///
    /// Returns error if compilation fails.
    pub fn compile<M>(
        &self,
        source: impl AsRef<str>,
        _additional_metadata: Option<PromptMetadata<M>>,
    ) -> Result<PromptFunction<M>>
    where
        M: serde::de::DeserializeOwned + Default + Clone,
    {
        let prompt: ParsedPrompt<M> = self.parse(source.as_ref())?;
        Ok(PromptFunction { prompt })
    }

    /// Processes and resolves all metadata for a prompt template.
    ///
    /// # Arguments
    ///
    /// * `source` - The template source
    /// * `additional_metadata` - Additional metadata to include
    ///
    /// # Returns
    ///
    /// Returns the fully processed metadata.
    ///
    /// # Errors
    ///
    /// Returns error if parsing fails.
    pub fn render_metadata<M>(
        &self,
        source: impl AsRef<str>,
        additional_metadata: Option<PromptMetadata<M>>,
    ) -> Result<PromptMetadata<M>>
    where
        M: serde::de::DeserializeOwned + Default + Clone,
    {
        let parsed: ParsedPrompt<M> = self.parse(source.as_ref())?;
        self.resolve_metadata(parsed.metadata, additional_metadata)
    }

    /// Merges multiple metadata objects together, resolving tools and schemas.
    ///
    /// # Arguments
    ///
    /// * `base` - The base metadata object
    /// * `additional` - Additional metadata to merge
    ///
    /// # Returns
    ///
    /// Returns the merged and processed metadata.
    ///
    /// # Errors
    ///
    /// Returns error if resolution fails.
    pub fn resolve_metadata<M>(
        &self,
        mut base: PromptMetadata<M>,
        additional: Option<PromptMetadata<M>>,
    ) -> Result<PromptMetadata<M>>
    where
        M: Default + Clone,
    {
        // Merge additional metadata if provided
        if let Some(extra) = additional {
            if extra.model.is_some() {
                base.model = extra.model;
            }
            if extra.config.is_some() {
                base.config = extra.config;
            }
            if extra.tools.is_some() {
                base.tools = extra.tools;
            }
            if extra.input.is_some() {
                base.input = extra.input;
            }
            if extra.output.is_some() {
                base.output = extra.output;
            }
        }

        // Apply default model if none specified
        if base.model.is_none() {
            base.model.clone_from(&self.default_model);
        }

        // Resolve tool references
        base = self.resolve_tools(base);

        Ok(base)
    }

    /// Resolves tool names to their definitions.
    ///
    /// # Arguments
    ///
    /// * `meta` - The metadata containing tool references
    ///
    /// # Returns
    ///
    /// Returns metadata with resolved tool definitions.
    pub fn resolve_tools<M>(&self, mut meta: PromptMetadata<M>) -> PromptMetadata<M> {
        if let Some(tool_names) = &meta.tools {
            let mut resolved_defs = meta.tool_defs.take().unwrap_or_default();

            for name in tool_names {
                // Check registered tools first
                if let Some(def) = self.tools.get(name) {
                    resolved_defs.push(def.clone());
                } else if let Some(resolver) = &self.tool_resolver {
                    // Try resolver
                    if let Some(def) = resolver.resolve(name) {
                        resolved_defs.push(def);
                    }
                }
            }

            if !resolved_defs.is_empty() {
                meta.tool_defs = Some(resolved_defs);
            }
        }
        meta
    }

    /// Identifies all partial references in a template.
    ///
    /// # Arguments
    ///
    /// * `template` - The template to scan
    ///
    /// # Returns
    ///
    /// Returns a set of partial names referenced in the template.
    ///
    /// # Panics
    ///
    /// Panics if the internal regex pattern fails to compile (should never happen).
    #[must_use]
    #[allow(clippy::expect_used)]
    pub fn identify_partials(&self, template: &str) -> std::collections::HashSet<String> {
        let mut partials = std::collections::HashSet::new();
        // Simple regex-based partial detection: {{> partialName}}
        let re = regex::Regex::new(r"\{\{>\s*([a-zA-Z_][a-zA-Z0-9_.]*)\s*\}\}")
            .expect("internal regex pattern should compile");
        for cap in re.captures_iter(template) {
            if let Some(name) = cap.get(1) {
                partials.insert(name.as_str().to_string());
            }
        }
        partials
    }

    /// Resolves and registers all partials referenced in a template.
    ///
    /// This method recursively resolves partials, meaning if a partial itself
    /// contains partial references, those will also be resolved. Cycle detection
    /// prevents infinite loops when partials reference each other.
    ///
    /// # Arguments
    ///
    /// * `template` - The template containing partial references
    ///
    /// # Errors
    ///
    /// Returns error if a partial cannot be resolved.
    pub fn resolve_partials(&mut self, template: &str) -> Result<()> {
        let mut visited = std::collections::HashSet::new();
        self.resolve_partials_recursive(template, &mut visited)
    }

    /// Internal recursive implementation of partial resolution.
    ///
    /// # Arguments
    ///
    /// * `template` - The template containing partial references
    /// * `visited` - Set of partial names already being processed (for cycle detection)
    ///
    /// # Errors
    ///
    /// Returns error if a partial cannot be resolved or compiled.
    fn resolve_partials_recursive(
        &mut self,
        template: &str,
        visited: &mut std::collections::HashSet<String>,
    ) -> Result<()> {
        let partial_names = self.identify_partials(template);

        for name in partial_names {
            // Skip if already registered
            if self.handlebars.get_template(&name).is_some() {
                continue;
            }

            // Skip if we're already processing this partial (cycle detection)
            if visited.contains(&name) {
                continue;
            }

            // Mark as being processed
            visited.insert(name.clone());

            // Try resolver
            #[allow(clippy::collapsible_if)]
            if let Some(resolver) = &self.partial_resolver {
                if let Some(source) = resolver.resolve(&name) {
                    self.handlebars
                        .register_template_string(&name, source.clone())
                        .map_err(|e| DotpromptError::CompilationError(e.to_string()))?;

                    // Recursively resolve partials in the resolved content
                    self.resolve_partials_recursive(&source, visited)?;
                }
            }
        }
        Ok(())
    }

    /// Processes schema definitions in picoschema format into standard JSON Schema.
    ///
    /// This resolves any compact picoschema syntax in the input/output schemas
    /// to their full JSON Schema equivalents.
    ///
    /// # Arguments
    ///
    /// * `meta` - The prompt metadata containing schema definitions
    ///
    /// # Returns
    ///
    /// Returns the processed metadata with expanded schemas.
    ///
    /// # Errors
    ///
    /// Returns error if picoschema conversion fails.
    pub fn render_picoschema<M>(&self, mut meta: PromptMetadata<M>) -> Result<PromptMetadata<M>>
    where
        M: Default + Clone,
    {
        use crate::picoschema::picoschema_to_json_schema;

        // Process input schema if present
        #[allow(clippy::collapsible_if)]
        if let Some(ref mut input) = meta.input {
            if let Some(ref schema) = input.schema {
                let converted = picoschema_to_json_schema(schema)?;
                input.schema = Some(converted);
            }
        }

        // Process output schema if present
        #[allow(clippy::collapsible_if)]
        if let Some(ref mut output) = meta.output {
            if let Some(ref schema) = output.schema {
                let converted = picoschema_to_json_schema(schema)?;
                output.schema = Some(converted);
            }
        }

        Ok(meta)
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_new_dotprompt() {
        let dp = Dotprompt::new(None);
        assert!(dp.tools.is_empty());
    }

    #[test]
    fn test_parse() {
        let dp = Dotprompt::new(None);
        let source = "---\nmodel: gemini-pro\n---\nHello!";
        let parsed: ParsedPrompt = dp.parse(source).expect("parse should succeed");
        assert_eq!(parsed.metadata.model, Some("gemini-pro".to_string()));
    }

    #[test]
    fn test_render_simple() {
        let dp = Dotprompt::new(None);
        let source = "Hello {{name}}!";
        let data = DataArgument {
            input: Some(json!({"name": "World"})),
            ..Default::default()
        };

        let rendered = dp
            .render(source, &data, None::<PromptMetadata>)
            .expect("render should succeed");
        assert_eq!(rendered.messages.len(), 1);
    }

    #[test]
    fn test_define_tool() {
        let mut dp = Dotprompt::new(None);
        let tool = ToolDefinition {
            name: "test".to_string(),
            description: Some("Test tool".to_string()),
            input_schema: HashMap::new(),
            output_schema: None,
        };
        dp.define_tool(tool);
        assert!(dp.tools.contains_key("test"));
    }

    #[test]
    fn test_resolve_partials_cycle_detection() {
        use std::sync::{Arc, Mutex};

        // Define the resolver struct first (before any statements)
        struct CyclicResolver {
            counts: Arc<Mutex<HashMap<String, i32>>>,
        }

        impl crate::types::PartialResolver for CyclicResolver {
            fn resolve(&self, name: &str) -> Option<String> {
                *self
                    .counts
                    .lock()
                    .expect("lock should not be poisoned")
                    .get_mut(name)
                    .expect("partial name should exist in counts") += 1;
                match name {
                    "partialA" => Some("Content A {{> partialB}}".to_string()),
                    "partialB" => Some("Content B {{> partialA}}".to_string()),
                    _ => None,
                }
            }
        }

        // Track how many times each partial is resolved
        let call_counts: Arc<Mutex<HashMap<String, i32>>> = Arc::new(Mutex::new(HashMap::new()));
        call_counts
            .lock()
            .expect("lock should not be poisoned")
            .insert("partialA".to_string(), 0);
        call_counts
            .lock()
            .expect("lock should not be poisoned")
            .insert("partialB".to_string(), 0);

        let counts_clone = Arc::clone(&call_counts);

        let resolver = CyclicResolver {
            counts: counts_clone,
        };

        let options = DotpromptOptions {
            partial_resolver: Some(Box::new(resolver)),
            ..Default::default()
        };

        let mut dp = Dotprompt::new(Some(options));

        // Template that starts the cycle
        let template = "Start {{> partialA}} End";

        // This should complete without infinite recursion
        dp.resolve_partials(template)
            .expect("resolve_partials should succeed");

        // Each partial should only be resolved once despite the cycle
        let counts = call_counts.lock().expect("lock should not be poisoned");
        assert_eq!(
            *counts
                .get("partialA")
                .expect("partialA should exist in counts"),
            1,
            "partialA should be resolved exactly once"
        );
        assert_eq!(
            *counts
                .get("partialB")
                .expect("partialB should exist in counts"),
            1,
            "partialB should be resolved exactly once"
        );
        drop(counts);
    }
}
