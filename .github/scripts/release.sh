#!/usr/bin/env bash
# Copyright 2025 Google LLC
#
# Licensed under the Apache License, Version 2.0 (the "License");
# you may not use this file except in compliance with the License.
# You may obtain a copy of the License at
#
#     http://www.apache.org/licenses/LICENSE-2.0
#
# Unless required by applicable law or agreed to in writing, software
# distributed under the License is distributed on an "AS IS" BASIS,
# WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
# See the License for the specific language governing permissions and
# limitations under the License.

set -euo pipefail
umask 077

AR_PROJECT="oss-exit-gate-prod"
AR_REPO="dotprompt--npm"
REGISTRY_HOST="us-npm.pkg.dev/${AR_PROJECT}/${AR_REPO}"
REGISTRY_URL="https://${REGISTRY_HOST}/"
MANIFEST_BUCKET="gs://oss-exit-gate-prod-projects-bucket/dotprompt/npm/manifests"

PKG_NAME="${PKG_NAME:-dotprompt}"
PKG_VERSION="${PKG_VERSION:-$(jq -er '.version' js/package.json)}"
RELEASE_TAG="${RELEASE_TAG:-next}"
RUN_ID="${RUN_ID:-$(date -u +%Y%m%dT%H%M%SZ)}"
RUN_ATTEMPT="${RUN_ATTEMPT:-$$}"

work_dir="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/dotprompt-exit-gate.XXXXXX")"
npmrc_path="${work_dir}/exit-gate.npmrc"
manifest_path="${work_dir}/manifest.json"
cleanup() {
  rm -rf "${work_dir}"
  if [[ -n "${TARBALL:-}" ]] && [[ -f "${TARBALL}" ]]; then
    rm -f "${TARBALL}"
  fi
}
trap cleanup EXIT

if [[ -z "${TARBALL:-}" ]] || [[ ! -f "${TARBALL}" ]]; then
  echo "ERROR: Pre-packed TARBALL not found: ${TARBALL:-<unset>}" >&2
  exit 1
fi

ACCESS_TOKEN="$(gcloud auth print-access-token)"
if [[ -z "${ACCESS_TOKEN}" ]]; then
  echo "ERROR: Failed to obtain OAuth access token from gcloud." >&2
  exit 1
fi
if [[ "${GITHUB_ACTIONS:-}" == "true" ]]; then
  echo "::add-mask::${ACCESS_TOKEN}"
fi

{
  printf 'registry=%s\n' "${REGISTRY_URL}"
  printf '//%s/:always-auth=true\n' "${REGISTRY_HOST}"
  printf '//%s/:_authToken=%s\n' "${REGISTRY_HOST}" "${ACCESS_TOKEN}"
} > "${npmrc_path}"

(
  cd "${work_dir}"
  NPM_CONFIG_USERCONFIG="${npmrc_path}" npm publish "${TARBALL}" \
    --ignore-scripts \
    --tag "${RELEASE_TAG}" \
    --access public \
    --provenance=false \
    --registry="${REGISTRY_URL}"
)

jq -n \
  --arg name "${PKG_NAME}" \
  --arg ver "${PKG_VERSION}" \
  --arg tag "${RELEASE_TAG}" \
  '{
    publish_all: false,
    publishing_groups: [
      {
        packages: [
          { name: $name, version: $ver }
        ]
      }
    ],
    registry_config: {
      npm: {
        tags: [$tag]
      }
    }
  }' > "${manifest_path}"

manifest_uri="${MANIFEST_BUCKET}/manifest-${PKG_VERSION}-${RUN_ID}-${RUN_ATTEMPT}.json"
gcloud storage cp --if-generation-match=0 "${manifest_path}" "${manifest_uri}"

echo "Uploaded OSS Exit Gate manifest for ${PKG_NAME}@${PKG_VERSION} (tag: ${RELEASE_TAG}): ${manifest_uri}"
