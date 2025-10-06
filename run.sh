#!/bin/bash
# Convenience script to run the gmail-cli

cd "$(dirname "$0")"
poetry run python src/main.py
