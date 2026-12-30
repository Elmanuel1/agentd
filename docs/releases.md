# Releases

Each version tag (`v*`) publishes:

| What | Where | For |
|---|---|---|
| agentd's image, `linux/amd64` and `linux/arm64` | `ghcr.io/elmanuel1/agentd:<tag>` | running agentd |
| agentd's SQL migrations, `migrations/V*.sql` | `agentd-migrations-<tag>.tar.gz` on the tag's GitHub release | your own migration tool |

The release workflow is `.github/workflows/release.yml`. It builds each architecture natively and attaches build
provenance and an SBOM to the image. It signs the image and the archive keylessly with Sigstore, so a signature
proves the file came from this workflow on a version tag. It holds no cloud credential: you copy or pull the release
yourself.

## Quickstart: deploy a release

1. Read the image's digest and check its signature:

   ```bash
   docker buildx imagetools inspect ghcr.io/elmanuel1/agentd:v0.1.0
   cosign verify ghcr.io/elmanuel1/agentd@sha256:<digest> \
     --certificate-oidc-issuer https://token.actions.githubusercontent.com \
     --certificate-identity-regexp '^https://github\.com/Elmanuel1/agentd/\.github/workflows/release\.yml@refs/tags/v'
   ```

2. Download the migrations and check their signature:

   ```bash
   gh release download v0.1.0 --repo Elmanuel1/agentd --pattern 'agentd-migrations-*'
   cosign verify-blob agentd-migrations-v0.1.0.tar.gz \
     --bundle agentd-migrations-v0.1.0.tar.gz.sigstore.json \
     --certificate-oidc-issuer https://token.actions.githubusercontent.com \
     --certificate-identity-regexp '^https://github\.com/Elmanuel1/agentd/\.github/workflows/release\.yml@refs/tags/v'
   ```

3. Apply `migrations/V*.sql` in version order with your tool, as a login that owns agentd's schema. The files follow
   Flyway's naming (`V<version>__<description>.sql`).

4. Run the image, pinned by digest, never by tag.

## Cutting a release

Tag a commit on `main` and push the tag:

```bash
git tag v0.1.0 <commit> && git push origin v0.1.0
```

A tag with a suffix, such as `v0.1.4-rc.1`, is a release candidate: it publishes the same image and archive, and its
GitHub release is a prerelease, never the latest release. Cut one from a pull request's head to test it on stage
before the pull request merges; the next candidate of the same version is `-rc.2`, and the version itself is tagged
on `main` once it merges.

GitHub's container registry makes a package private when it is first pushed, and the workflow's token cannot change
that. After the first release, set the `agentd` package to public once, in its settings (Package settings, Danger
Zone, Change visibility). Later releases keep that visibility.
