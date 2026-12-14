---
name: obuntu-make-service
description: Scaffold a hardened backend API, web app, or microservice on Obuntu (FastAPI, Go, Node/TS, Rust, Laravel, Rails, .NET) with rootless Podman/Docker compose and CE+ security defaults.
---

# Obuntu Make Backend Service Skill

Use this skill when scaffolding a new backend API, web service, or full-stack project on Obuntu.

## Workflow
1. **Scaffold:** Run `obuntu-scaffold service <name> --stack <fastapi|go|node|rust|laravel|rails|dotnet> [--db postgres|redis|sqlite]`. This writes `/healthz` with a passing test, a non-root `Containerfile`, a hardened `compose.yaml` and a `Makefile` (`dev`, `test`, `up`, `down`, `db`). For Laravel, Rails and .NET, run `make bootstrap` once to generate the framework itself.
2. **Dev layout:** Run `tdl` (`obuntu-dev layout`) in the project for a tmux workspace with the editor, the default AI agent and a shell.
3. **Local databases (nothing running when idle):** Use `make db` for the project's own rootless Podman database, or `obuntu-dev db start postgres|redis` for a shared throwaway one. Stop them when you're done.
4. **Remote port forwarding:** `fip <host> <port...>` (`obuntu-dev forward`) forwards remote ports to `127.0.0.1` over SSH, and works over Tailscale, WireGuard or a plain LAN.
5. **Security & CE+ defaults:**
   - Never commit `.env`, API keys, or certificates.
   - Run containers as non-root (`USER 10001`).
   - Bind local dev listeners to `127.0.0.1`, never `0.0.0.0` unless explicitly intended.
   - Include a `/healthz` endpoint and automated tests before finishing.
