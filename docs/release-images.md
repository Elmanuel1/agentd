# Release images

Each version tag (`v*`) publishes two images to GitHub's container registry, for `linux/amd64` and `linux/arm64`:

| Image | What it runs |
|---|---|
| `ghcr.io/elmanuel1/agentd:<tag>` | agentd (`docker/Dockerfile`) |
| `ghcr.io/elmanuel1/agentd-migrations:<tag>` | agentd's database migrations (`deploy/migrations.Dockerfile`) |

The release workflow is `.github/workflows/release-images.yml`. It builds each architecture natively, attaches build
provenance and an SBOM to each image, and signs each multi-architecture image keylessly with Sigstore. It holds no
cloud credential; deployers copy or pull the images themselves.

## Quickstart: deploy a release

1. Pick the tag and read its digest from the release run's summary, or:

   ```bash
   docker buildx imagetools inspect ghcr.io/elmanuel1/agentd:v0.1.0
   ```

2. Check the signature: it must come from this repository's release workflow on a version tag.

   ```bash
   cosign verify ghcr.io/elmanuel1/agentd@sha256:<digest> \
     --certificate-oidc-issuer https://token.actions.githubusercontent.com \
     --certificate-identity-regexp '^https://github.com/Elmanuel1/agentd/\.github/workflows/release-images\.yml@refs/tags/v'
   ```

3. Pin the image by digest in your deployment, never by tag.

## Cutting a release

Tag a commit on `main` and push the tag:

```bash
git tag v0.1.0 <commit> && git push origin v0.1.0
```

GitHub's container registry makes a package private when it is first pushed, and the workflow's token cannot change
that. After the first release, set `agentd` and `agentd-migrations` to public once, in each package's settings
(Package settings, Danger Zone, Change visibility). Later releases keep that visibility.
