#!/usr/bin/env bash
# shellcheck disable=SC2034 # Variables are consumed by the sourcing scripts.
# Shared local runtime defaults. Sourced by the runner and read-only preflight.
AI_PYTHON="${POKOIN_AI_PYTHON:-$HOME/Projects/AI/ai-toolkit/venv/bin/python}"
GPU_LEASE_BIN="${POKOIN_GPU_LEASE:-$HOME/bin/gpu-lease}"
DUMP_BIN="${POKOIN_CT_DUMP_BIN:-$HOME/services/pokoin-cardtrader/current/pokoin-cardtrader-listing-dump}"
PRICE_BIN="${POKOIN_CT_PRICE_BIN:-$HOME/services/pokoin-cardtrader/current/pokoin-cardtrader-price-cache}"
SOLD_BIN="${POKOIN_CT_SOLD_BIN:-$HOME/services/pokoin-cardtrader/current/pokoin-cardtrader-sold}"
CARD_REFRESH_BIN="${POKOIN_CARD_REFRESH_BIN:-$HOME/.local/lib/card-refresh/current/daily-card-refresh.sh}"
