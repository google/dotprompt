// Copyright 2025 Google LLC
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

package dotprompt

import (
	"fmt"
	"regexp"
	"slices"
	"strings"

	"github.com/goccy/go-yaml"
)

// MessageSource is a message with a source string and optional content and
// metadata.
type MessageSource struct {
	Role     Role           `json:"role" yaml:"role"`
	Source   string         `json:"source" yaml:"source"`
	Content  []Part         `json:"content" yaml:"content"`
	Metadata map[string]any `json:"metadata" yaml:"metadata"`
}

var (
	// FrontmatterAndBodyRegex is a regular expression to match YAML frontmatter
	// delineated by `---` markers. Allows blank lines and license headers (lines
	// starting with #) before the first ---.
	FrontmatterAndBodyRegex = regexp.MustCompile(
		`^(?:(?:#[^\n]*|[ \t]*)\n)*---\s*(?:\r\n|\r|\n)([\s\S]*?)(?:\r\n|\r|\n)---\s*(?:\r\n|\r|\n)([\s\S]*)$`)

	// EmptyFrontmatterRegex is a regular expression to match empty YAML
	// frontmatter (where there's no content between the frontmatter markers).
	// Also allows blank lines and license headers before the first ---.
	EmptyFrontmatterRegex = regexp.MustCompile(`^(?:(?:#[^\n]*|[ \t]*)\n)*---\s*\n---\s*\n([\s\S]*)$`)
)

// Marker body prefixes; see markers.go for the full marker format.
const (
	roleMarkerBodyPrefix    = "role:"
	mediaMarkerBodyPrefix   = "media:url "
	sectionMarkerBodyPrefix = "section "
)

// ReservedMetadataKeywords is a list of keywords that are reserved for metadata
// in the frontmatter of a .prompt file. These keys are processed differently
// from extension metadata.
var ReservedMetadataKeywords = []string{
	// NOTE: KEEP SORTED
	"config",
	"description",
	"ext",
	"input",
	"maxTurns",
	"model",
	"name",
	"output",
	"raw",
	"toolDefs",
	"tools",
	"variant",
	"version",
}

// convertNamespacedEntryToNestedObject converts a namespaced entry to a nested
// object.
//
// For example, 'foo.bar': 'value' becomes { foo: { bar: 'value' } }
func convertNamespacedEntryToNestedObject(
	key string,
	value any,
	obj map[string]map[string]any,
) map[string]map[string]any {
	// NOTE: Goes only a single level deep.
	if obj == nil {
		obj = make(map[string]map[string]any)
	}

	lastDotIndex := strings.LastIndex(key, ".")
	ns := key[:lastDotIndex]
	field := key[lastDotIndex+1:]

	// Ensure the namespace exists.
	if _, exists := obj[ns]; !exists {
		obj[ns] = make(map[string]any)
	}

	obj[ns][field] = value
	return obj
}

// extractFrontmatterAndBody extracts the frontmatter and body from a .prompt
// file.
func extractFrontmatterAndBody(source string) (string, string) {
	match := FrontmatterAndBodyRegex.FindStringSubmatch(source)
	if match == nil {
		// Try the empty frontmatter pattern
		match = EmptyFrontmatterRegex.FindStringSubmatch(source)
		if match == nil {
			// No frontmatter markers: frontmatter is empty, body is the source.
			return "", source
		}
		return "", match[1]
	}
	frontmatter, body := match[1], match[2]
	return frontmatter, body
}

// ParseDocument parses a document containing YAML frontmatter and a template
// content section.  The frontmatter contains metadata and configuration for the
// prompt.
func ParseDocument(source string) (ParsedPrompt, error) {
	frontmatter, body := extractFrontmatterAndBody(source)
	promptMetadata := PromptMetadata{
		Ext: make(map[string]map[string]any),
	}

	if frontmatter != "" {
		var parsedMetadata map[string]any
		// The github.com/goccy/go-yaml library can panic on certain malformed YAML
		// so we need to use a custom error handler to recover from panics
		var err error
		func() {
			defer func() {
				if r := recover(); r != nil {
					err = fmt.Errorf("panic while parsing YAML: %v", r)
				}
			}()
			err = yaml.Unmarshal([]byte(frontmatter), &parsedMetadata)
		}()

		if err != nil {
			fmt.Printf("Dotprompt: Error parsing YAML frontmatter: %v\n", err)
			// Return a basic ParsedPrompt with just the template
			return ParsedPrompt{
				PromptMetadata: promptMetadata,
				Template:       trimUnicodeSpacesExceptNewlines(source),
			}, nil
		}

		raw := copyMapping(parsedMetadata)
		pruned := PromptMetadata{
			Ext: make(map[string]map[string]any),
		}
		ext := make(map[string]map[string]any)

		for key, value := range raw {
			if slices.Contains(ReservedMetadataKeywords, key) {
				// Add to pruned metadata.
				switch key {
				case "name":
					pruned.Name = stringOrEmpty(value)
				case "description":
					pruned.Description = stringOrEmpty(value)
				case "variant":
					pruned.Variant = stringOrEmpty(value)
				case "version":
					pruned.Version = stringOrEmpty(value)
				case "maxTurns":
					pruned.MaxTurns = intOrZero(value)
				case "model":
					pruned.Model = stringOrEmpty(value)
				case "config":
					if configMap, ok := value.(map[string]any); ok {
						pruned.Config = configMap
					}
				case "tools":
					if toolsSlice, ok := value.([]any); ok {
						tools := make([]string, 0, len(toolsSlice))
						for _, t := range toolsSlice {
							if toolStr, ok := t.(string); ok {
								tools = append(tools, toolStr)
							}
						}
						pruned.Tools = tools
					}
				case "toolDefs":
					if toolDefsSlice, ok := value.([]any); ok {
						toolDefs := make([]ToolDefinition, 0, len(toolDefsSlice))
						for _, td := range toolDefsSlice {
							if tdMap, ok := td.(map[string]any); ok {
								toolDef := ToolDefinition{
									Name:        stringOrEmpty(tdMap["name"]),
									Description: stringOrEmpty(tdMap["description"]),
								}
								if inputSchema, ok := tdMap["inputSchema"].(map[string]any); ok {
									toolDef.InputSchema = inputSchema
								}
								if outputSchema, ok := tdMap["outputSchema"].(map[string]any); ok {
									toolDef.OutputSchema = outputSchema
								}
								toolDefs = append(toolDefs, toolDef)
							}
						}
						pruned.ToolDefs = toolDefs
					}
				case "input":
					if inputMap, ok := value.(map[string]any); ok {
						if defaultMap, ok := inputMap["default"].(map[string]any); ok {
							pruned.Input.Default = defaultMap
						}
						if schemaMap, ok := inputMap["schema"].(map[string]any); ok {
							pruned.Input.Schema = schemaMap
						}
						if schemaMap, ok := inputMap["schema"].(string); ok {
							pruned.Input.Schema = schemaMap
						}
					}
				case "output":
					if outputMap, ok := value.(map[string]any); ok {
						if formatMap, ok := outputMap["format"].(string); ok {
							pruned.Output.Format = formatMap
						}
						if schemaMap, ok := outputMap["schema"].(map[string]any); ok {
							pruned.Output.Schema = schemaMap
						}
						if schemaMap, ok := outputMap["schema"].(string); ok {
							pruned.Output.Schema = schemaMap
						}
					}
				}
			} else if strings.Contains(key, ".") {
				convertNamespacedEntryToNestedObject(key, value, ext)
			}
		}

		// Set the raw and ext fields
		pruned.Raw = raw
		pruned.Ext = ext

		return ParsedPrompt{
			PromptMetadata: pruned,
			Template:       strings.TrimSpace(body),
		}, nil
	}

	// If we have a body from frontmatter extraction, use it
	if body != "" {
		return ParsedPrompt{
			PromptMetadata: promptMetadata,
			Template:       trimUnicodeSpacesExceptNewlines(body),
		}, nil
	}

	// No frontmatter or body extracted, return the original source as template
	return ParsedPrompt{
		PromptMetadata: promptMetadata,
		Template:       source,
	}, nil
}

// ToMessages converts a rendered template string into an array of messages.
//
// Only markers carrying nonce are honored, i.e. those of the form
// <<<dotprompt:{nonce}:{body}>>> emitted by the role, history, section and
// media helpers during the render that produced renderedString. Anything else
// that looks like a marker stays literal text. The nonce must be 32 lowercase
// hex characters; otherwise an error is returned.
func ToMessages(renderedString string, nonce string, data *DataArgument) ([]Message, error) {
	// Both regexps embed the nonce, so they can't be package-level. Compile
	// them once here rather than per message source; toParts runs for every
	// message on the render hot path.
	roleRe, err := roleAndHistoryMarkerRegex(nonce)
	if err != nil {
		return nil, err
	}
	mediaRe, err := mediaAndSectionMarkerRegex(nonce)
	if err != nil {
		return nil, err
	}

	// Create the initial message source with empty content.
	ms := &MessageSource{
		Role:   RoleUser,
		Source: "",
	}
	messageSources := []*MessageSource{ms}

	for _, piece := range splitByMarkers(renderedString, roleRe) {
		switch {
		case !piece.isMarker:
			// Add the text to the current message source.
			messageSources[len(messageSources)-1].Source += piece.value
		case piece.value == "history":
			// Add the history messages to the message sources.
			var msgs []Message
			if data != nil && data.Messages != nil {
				msgs = data.Messages
			}

			historyMessages, err := transformMessagesToHistory(msgs)
			if err != nil {
				return nil, err
			}

			for _, msg := range historyMessages {
				messageSources = append(messageSources, &MessageSource{
					Role:     msg.Role,
					Content:  msg.Content,
					Metadata: msg.Metadata,
				})
			}

			newMs := &MessageSource{
				Role:   RoleModel,
				Source: "",
			}
			messageSources = append(messageSources, newMs)
		default:
			// The regex guarantees the body is "role:<name>" here.
			role := Role(strings.TrimPrefix(piece.value, roleMarkerBodyPrefix))

			if messageSources[len(messageSources)-1].Source != "" &&
				trimUnicodeSpacesExceptNewlines(messageSources[len(messageSources)-1].Source) != "" {
				// If the current message has content, create a new message.
				newMs := &MessageSource{
					Role:   role,
					Source: "",
				}
				messageSources = append(messageSources, newMs)
			} else {
				// Otherwise, update the role of the current message.
				messageSources[len(messageSources)-1].Role = role
			}
		}
	}

	messages, err := messageSourcesToMessages(messageSources, mediaRe)
	if err != nil {
		return nil, err
	}

	if data != nil {
		return insertHistory(messages, data.Messages)
	}
	return insertHistory(messages, []Message{})
}

// messageSourcesToMessages converts an array of message sources to an array of
// messages. mediaRe is the render's media and section marker regexp (see
// mediaAndSectionMarkerRegex).
func messageSourcesToMessages(
	messageSources []*MessageSource,
	mediaRe *regexp.Regexp,
) ([]Message, error) {
	messages := []Message{}

	for _, m := range messageSources {
		// Only skip messages that have both empty Content and empty Source.
		if m.Content == nil && strings.TrimSpace(m.Source) == "" {
			continue
		}

		out := Message{
			Role: m.Role,
		}

		if m.Content != nil {
			out.Content = m.Content
		} else {
			parts, err := toParts(m.Source, mediaRe)
			if err != nil {
				return nil, err
			}
			out.Content = parts
		}

		if m.Metadata != nil {
			out.Metadata = m.Metadata
		}

		messages = append(messages, out)
	}

	return messages, nil
}

// transformMessagesToHistory adds history metadata to an array of messages.
func transformMessagesToHistory(messages []Message) ([]Message, error) {
	result := make([]Message, len(messages))

	for i, message := range messages {
		newMetadata := copyMapping(message.Metadata)
		newMetadata["purpose"] = "history"
		result[i] = Message{
			Role:        message.Role,
			Content:     message.Content,
			HasMetadata: HasMetadata{Metadata: newMetadata},
		}
	}

	return result, nil
}

// messagesHaveHistory checks if the messages have history metadata.
func messagesHaveHistory(messages []Message) bool {
	for _, msg := range messages {
		if msg.Metadata != nil {
			if purpose, ok := msg.Metadata["purpose"]; ok {
				if purpose == "history" {
					return true
				}
			}
		}
	}

	return false
}

// insertHistory inserts historical messages into the conversation.
//
// The history is inserted at:
// - The end of the conversation if there is no history or no user message.
// - Before the last user message if there is a user message.
//
// The history is not inserted:
// - If it already exists in the messages.
// - If there is no user message.
func insertHistory(messages []Message, history []Message) ([]Message, error) {
	// If we have no history or find an existing instance of history, return the
	// original messages.
	h := len(history)
	if h == 0 || messagesHaveHistory(messages) {
		return messages, nil
	}

	// If there are no messages, return the history.
	if len(messages) == 0 {
		return history, nil
	}

	// If the last message is a user message, insert history before it.
	lastMessage := messages[len(messages)-1]
	if lastMessage.Role == RoleUser {
		m := len(messages)
		result := make([]Message, 0, m-1+h+1)

		// Sandwich the history between the last user message and the new user
		// message.
		result = append(result, messages[:m-1]...)
		result = append(result, history...)
		result = append(result, lastMessage)

		return result, nil
	}

	// Otherwise, append history to the end of the messages.
	return append(messages, history...), nil
}

// toParts converts a source string into an array of parts (text, media, or
// metadata).
//
// Also processes media and section markers matched by mediaRe, the render's
// media and section marker regexp (see mediaAndSectionMarkerRegex).
func toParts(source string, mediaRe *regexp.Regexp) ([]Part, error) {
	parts := []Part{}
	for _, piece := range splitByMarkers(source, mediaRe) {
		part, err := parsePart(piece)
		if err != nil {
			return nil, err
		}
		parts = append(parts, part)
	}

	return parts, nil
}

// parsePart parses a part from a piece of rendered template.
func parsePart(piece markerPiece) (Part, error) {
	switch {
	case !piece.isMarker:
		return parseTextPart(piece.value)
	case strings.HasPrefix(piece.value, mediaMarkerBodyPrefix):
		return parseMediaPart(piece.value)
	default:
		// The regex guarantees the body is "section <name>" here.
		return parseSectionPart(piece.value)
	}
}

// parseMediaPart parses a media part from a marker body
// ("media:url <url> [<contentType>]").
func parseMediaPart(body string) (*MediaPart, error) {
	if !strings.HasPrefix(body, mediaMarkerBodyPrefix) {
		return nil, fmt.Errorf(
			"invalid media piece: %s; expected prefix %s",
			body, mediaMarkerBodyPrefix)
	}

	fields := strings.Split(body, " ")
	n := len(fields)

	var url, contentType string
	switch n {
	case 3:
		url, contentType = fields[1], fields[2]
	case 2:
		url = fields[1]
	default:
		return nil, fmt.Errorf(
			"invalid media piece: %s; expected 2 or 3 fields, found %d",
			body, n)
	}

	mediaPart := &MediaPart{
		Media: Media{
			URL: url,
		},
		HasMetadata: HasMetadata{},
	}

	// Only set ContentType if it's not empty (for JSON omitempty to work)
	if contentType != "" && strings.TrimSpace(contentType) != "" {
		mediaPart.Media.ContentType = contentType
	}

	return mediaPart, nil
}

// parseSectionPart parses a section part from a marker body
// ("section <name>").
func parseSectionPart(body string) (*PendingPart, error) {
	if !strings.HasPrefix(body, sectionMarkerBodyPrefix) {
		return nil, fmt.Errorf(
			"invalid section piece: %s; expected prefix %s",
			body, sectionMarkerBodyPrefix)
	}

	fields := strings.Split(body, " ")
	n := len(fields)
	if n != 2 {
		return nil, fmt.Errorf(
			"invalid section piece: %s; expected 2 fields, found %d", body, n)
	}

	sectionType := strings.TrimSpace(fields[1])
	pendingPart := NewPendingPart()
	pendingPart.SetMetadata("purpose", sectionType)

	return pendingPart, nil
}

// parseTextPart parses a text part from a piece of rendered template.
func parseTextPart(piece string) (*TextPart, error) {
	return &TextPart{
		HasMetadata: HasMetadata{},
		Text:        piece,
	}, nil
}
