/* SPDX-License-Identifier: MIT
 * One static TLS client, polled by Rust. No OS, allocator, clock or entropy fallback.
 */
#include "bearssl.h"
#include <string.h>
#include "roots.h"
static br_ssl_client_context sc;
static br_x509_minimal_context xc;
static unsigned char iobuf[BR_SSL_BUFSIZE_MONO];
int fh_tls_start(const char *host, uint32_t unix_time, const void *entropy) {
    static const uint16_t suites[] = {
        BR_TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256,
        BR_TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256,
        BR_TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384,
        BR_TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384
    };
    br_ssl_client_zero(&sc);
    br_ssl_engine_set_versions(&sc.eng, BR_TLS12, BR_TLS12);
    br_ssl_engine_set_suites(&sc.eng, suites, sizeof suites / sizeof suites[0]);
    br_x509_minimal_init(&xc, &br_sha256_vtable, TAs, TAs_NUM);
    br_ssl_engine_set_x509(&sc.eng, &xc.vtable);
    br_ssl_engine_set_prf_sha256(&sc.eng, &br_tls12_sha256_prf);
    br_ssl_engine_set_prf_sha384(&sc.eng, &br_tls12_sha384_prf);
    br_ssl_engine_set_hash(&sc.eng, br_sha256_ID, &br_sha256_vtable);
    br_ssl_engine_set_hash(&sc.eng, br_sha384_ID, &br_sha384_vtable);
    br_ssl_engine_set_hash(&sc.eng, br_sha512_ID, &br_sha512_vtable);
    br_x509_minimal_set_hash(&xc, br_sha256_ID, &br_sha256_vtable);
    br_x509_minimal_set_hash(&xc, br_sha384_ID, &br_sha384_vtable);
    br_x509_minimal_set_hash(&xc, br_sha512_ID, &br_sha512_vtable);
    br_ssl_engine_set_ec(&sc.eng, &br_ec_all_m15);
    br_ssl_engine_set_rsavrfy(&sc.eng, &br_rsa_i15_pkcs1_vrfy);
    br_ssl_engine_set_ecdsa(&sc.eng, &br_ecdsa_i15_vrfy_asn1);
    br_x509_minimal_set_rsa(&xc, &br_rsa_i15_pkcs1_vrfy);
    br_x509_minimal_set_ecdsa(&xc, &br_ec_all_m15, &br_ecdsa_i15_vrfy_asn1);
    br_x509_minimal_set_minrsa(&xc, 256) /* bytes: require 2048-bit RSA */;
    br_ssl_engine_set_aes_ctr(&sc.eng, &br_aes_ct_ctr_vtable);
    br_ssl_engine_set_ghash(&sc.eng, &br_ghash_ctmul32);
    br_ssl_engine_set_gcm(&sc.eng, &br_sslrec_in_gcm_vtable, &br_sslrec_out_gcm_vtable);
    br_x509_minimal_set_time(&xc, 719528 + unix_time / 86400, unix_time % 86400);
    br_ssl_engine_set_buffer(&sc.eng, iobuf, sizeof iobuf, 0);
    br_ssl_engine_inject_entropy(&sc.eng, entropy, 32);
    return br_ssl_client_reset(&sc, host, 0);
}
unsigned fh_tls_state(void) { return br_ssl_engine_current_state(&sc.eng); }
int fh_tls_error(void) { return br_ssl_engine_last_error(&sc.eng); }
unsigned char *fh_tls_buf(unsigned which, size_t *len) {
    switch (which) {
    case 2: return br_ssl_engine_sendrec_buf(&sc.eng, len);
    case 4: return br_ssl_engine_recvrec_buf(&sc.eng, len);
    case 8: return br_ssl_engine_sendapp_buf(&sc.eng, len);
    case 16: return br_ssl_engine_recvapp_buf(&sc.eng, len);
    default: *len = 0; return 0;
    }
}
void fh_tls_ack(unsigned which, size_t len) {
    switch (which) {
    case 2: br_ssl_engine_sendrec_ack(&sc.eng, len); break;
    case 4: br_ssl_engine_recvrec_ack(&sc.eng, len); break;
    case 8: br_ssl_engine_sendapp_ack(&sc.eng, len); br_ssl_engine_flush(&sc.eng, 0); break;
    case 16: br_ssl_engine_recvapp_ack(&sc.eng, len); break;
    }
}
void fh_tls_clear(void) { memset(&sc, 0, sizeof sc); memset(&xc, 0, sizeof xc); memset(iobuf, 0, sizeof iobuf); }
