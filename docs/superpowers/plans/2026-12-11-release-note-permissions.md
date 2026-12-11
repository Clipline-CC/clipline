# Generate release notes with scoped GitHub permissions

- [ ] Reproduce the missing job isolation in repository workflow tests for Nightly and Stable.
- [ ] Put the notes API call in one reusable job with contents write access and no checkout,
  signing secrets or OIDC. Preserve the previous tag for each channel and fallback text.
- [ ] Pass only the Markdown file by artifact ID to each read-only build. Keep the unsigned
  input layout, signing approval, install verification and publication jobs intact.
- [ ] Test generated and fallback notes, check workflow syntax and run workspace gates.
  Merge into develop after CI. Do not publish a release.
