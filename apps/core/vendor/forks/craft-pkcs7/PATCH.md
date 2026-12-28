# Local RSA compatibility patch

Source from [craft-libs crates/pkcs7 at 9888a58](https://github.com/storytold/craft-libs/tree/9888a585552d872ec94734daf064f96a0a25c41e/crates/pkcs7).
The standalone manifest expands inherited workspace settings and uses rsa 0.10.0
to resolve [RUSTSEC-2023-0071](https://rustsec.org/advisories/RUSTSEC-2023-0071.html).
The verification code uses the stable PublicKey name. The native private-key
implementation remains AWS-LC. Upstream integration fixtures and build artifacts
are omitted. Licenses and attribution accompany this copy.

Rechecked against [the updated Craft revision](https://github.com/storytold/craft-libs/tree/90f476e863c557a9016366d374eb111b09e04a29/crates/pkcs7).
It still pins rsa 0.10.0-rc.18. Its production source has no changes that need porting.

The ASN.1 date conversion uses `time` with `large-dates` and retains the prior
calendar bounds. The extreme timestamp fallback is still covered by signing tests.

When upstream supports stable rsa and has replaced chrono, restore the Git
dependency in crates/sign, remove this directory, and rerun the signature
tests and cargo audit.
