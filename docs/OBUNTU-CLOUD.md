# Obuntu Cloud (separate, optional project)

Obuntu works 100% standalone — you never need a cloud account or management server to use Obuntu.

The optional **Obuntu Cloud** server (Cloudflare Workers + D1 service, Enterprise Center web console, and self-hosted console server) lives in its own open-source repository:

- **Repository:** https://github.com/obuntu-os/obuntu-cloud

This OS repository (`obuntu-os/obuntu`) keeps only the optional, dormant client (`obuntu-enterprise join --cloud …` and `obuntu-cloud.timer`), which stays inactive unless an organisation explicitly joins a server. For self-hosted Active Directory without any cloud service, see [OBUNTU-DIRECTORY.md](OBUNTU-DIRECTORY.md) and [ENTERPRISE.md](ENTERPRISE.md).
