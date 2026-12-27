# Vendored dependencies

## BearSSL 0.6

Source: https://bearssl.org/bearssl-0.6.tar.gz
License: MIT; see `bearssl-0.6/LICENSE.txt`.

The unused upstream `samples/` directory is omitted. It contains public example
private keys and sample servers that M-Deck does not build or use. The library
source, headers, license and cryptographic tests are retained. M-Deck's
`apps/fwhub/c/roots.pem` contains public CA certificates, not private keys.
