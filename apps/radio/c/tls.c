/* SPDX-License-Identifier: MPL-2.0
 * Copyright (C) 2026 Charles Vestal */
/* TLS 1.2 for apps/radio/tls.rs, on BearSSL's engine: one connection, polled, its record buffer the caller's.
 * Certificates aren't checked, as in the Radio firmware: a unit has no clock to check them by, and it's public radio.
 * So nothing secret goes over it.
 * The 15-bit arithmetic (i15, m15): it has no 32 x 32 -> 64 multiplies, which can corrupt registers on this CPU when
 * inlined among loads (felucca-bsp's docs/CPU.md). */
#include "bearssl.h"
#include <string.h>

/* Takes any chain, and keeps the first certificate's key for the handshake's signature. */
typedef struct {
    const br_x509_class *vtable;
    br_x509_decoder_context dec;
    int depth;
} any_t;

static br_ssl_client_context cc;
static any_t any;

static void start_chain(const br_x509_class **c, const char *name) { (void)name; ((any_t *)c)->depth = 0; }
static void start_cert(const br_x509_class **c, uint32_t len)
{
    (void)len;
    if (((any_t *)c)->depth == 0)
        br_x509_decoder_init(&((any_t *)c)->dec, 0, 0);
}
static void append(const br_x509_class **c, const unsigned char *b, size_t n)
{
    if (((any_t *)c)->depth == 0)
        br_x509_decoder_push(&((any_t *)c)->dec, b, n);
}
static void end_cert(const br_x509_class **c) { ((any_t *)c)->depth++; }
static unsigned end_chain(const br_x509_class **c)
{
    any_t *a = (any_t *)c;
    return a->depth && br_x509_decoder_get_pkey(&a->dec) ? 0u : (unsigned)BR_ERR_X509_EMPTY_CHAIN;
}
static const br_x509_pkey *get_pkey(const br_x509_class *const *c, unsigned *usages)
{
    if (usages)
        *usages = BR_KEYTYPE_KEYX | BR_KEYTYPE_SIGN;
    return br_x509_decoder_get_pkey(&((any_t *)c)->dec);
}
static const br_x509_class ANY = {sizeof(any_t), start_chain, start_cert, append, end_cert, end_chain, get_pkey};

/* A signature isn't checked: with any certificate taken, it would only say that the server has the key it sent. An RSA
 * one is, as BearSSL compares it itself; that one is quick. An ECDSA one took 3 s with P-384. */
static uint32_t any_signature(const br_ec_impl *ec, const void *hash, size_t n, const br_ec_public_key *pk, const void *sig,
    size_t sig_len)
{
    (void)ec; (void)hash; (void)n; (void)pk; (void)sig; (void)sig_len;
    return 1;
}
/* P-256, and P-384 for the few servers that insist on it, by BearSSL's slower code for any curve. */
static const br_ec_impl *on(int curve) { return curve == BR_EC_secp256r1 ? &br_ec_p256_m15 : &br_ec_prime_i15; }
static const unsigned char *generator(int c, size_t *n) { return on(c)->generator(c, n); }
static const unsigned char *order(int c, size_t *n) { return on(c)->order(c, n); }
static size_t xoff(int c, size_t *n) { return on(c)->xoff(c, n); }
static uint32_t mul(unsigned char *g, size_t n, const unsigned char *x, size_t xn, int c) { return on(c)->mul(g, n, x, xn, c); }
static size_t mulgen(unsigned char *r, const unsigned char *x, size_t xn, int c) { return on(c)->mulgen(r, x, xn, c); }
static uint32_t muladd(unsigned char *a, const unsigned char *b, size_t n, const unsigned char *x, size_t xn,
    const unsigned char *y, size_t yn, int c)
{
    return on(c)->muladd(a, b, n, x, xn, y, yn, c);
}
static const br_ec_impl CURVES = {
    (uint32_t)1 << BR_EC_secp256r1 | (uint32_t)1 << BR_EC_secp384r1, generator, order, xoff, mul, mulgen, muladd};

static const uint16_t SUITES[] = {
    BR_TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256, BR_TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256,
    BR_TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384, BR_TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384};

int radio_tls_start(const char *host, const void *entropy, void *buf, size_t len)
{
    br_ssl_engine_context *e = &cc.eng;
    br_ssl_client_zero(&cc);
    br_ssl_engine_set_versions(e, BR_TLS12, BR_TLS12);
    br_ssl_engine_set_suites(e, SUITES, sizeof SUITES / sizeof SUITES[0]);
    br_ssl_engine_set_rsavrfy(e, &br_rsa_i15_pkcs1_vrfy);
    br_ssl_engine_set_ec(e, &CURVES);
    br_ssl_engine_set_ecdsa(e, &any_signature);
    /* SHA-1 too: some servers still sign the exchange with it. */
    br_ssl_engine_set_hash(e, br_sha1_ID, &br_sha1_vtable);
    br_ssl_engine_set_hash(e, br_sha256_ID, &br_sha256_vtable);
    br_ssl_engine_set_hash(e, br_sha384_ID, &br_sha384_vtable);
    br_ssl_engine_set_hash(e, br_sha512_ID, &br_sha512_vtable);
    br_ssl_engine_set_prf_sha256(e, &br_tls12_sha256_prf);
    br_ssl_engine_set_prf_sha384(e, &br_tls12_sha384_prf);
    br_ssl_engine_set_gcm(e, &br_sslrec_in_gcm_vtable, &br_sslrec_out_gcm_vtable);
    br_ssl_engine_set_aes_ctr(e, &br_aes_small_ctr_vtable);
    br_ssl_engine_set_ghash(e, &br_ghash_ctmul32);
    any.vtable = &ANY;
    br_ssl_engine_set_x509(e, &any.vtable);
    br_ssl_engine_set_buffer(e, buf, len, 0);
    br_ssl_engine_inject_entropy(e, entropy, 32);
    return br_ssl_client_reset(&cc, host, 0);
}
unsigned radio_tls_state(void) { return br_ssl_engine_current_state(&cc.eng); }
int radio_tls_error(void) { return br_ssl_engine_last_error(&cc.eng); }
unsigned char *radio_tls_buf(unsigned which, size_t *len)
{
    switch (which) {
    case BR_SSL_SENDREC: return br_ssl_engine_sendrec_buf(&cc.eng, len);
    case BR_SSL_RECVREC: return br_ssl_engine_recvrec_buf(&cc.eng, len);
    case BR_SSL_SENDAPP: return br_ssl_engine_sendapp_buf(&cc.eng, len);
    case BR_SSL_RECVAPP: return br_ssl_engine_recvapp_buf(&cc.eng, len);
    default: *len = 0; return 0;
    }
}
void radio_tls_ack(unsigned which, size_t len)
{
    switch (which) {
    case BR_SSL_SENDREC: br_ssl_engine_sendrec_ack(&cc.eng, len); break;
    case BR_SSL_RECVREC: br_ssl_engine_recvrec_ack(&cc.eng, len); break;
    case BR_SSL_SENDAPP: br_ssl_engine_sendapp_ack(&cc.eng, len); br_ssl_engine_flush(&cc.eng, 0); break;
    case BR_SSL_RECVAPP: br_ssl_engine_recvapp_ack(&cc.eng, len); break;
    }
}
