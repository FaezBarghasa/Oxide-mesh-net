#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/../workers/oxide-worker"
npx wrangler deploy
