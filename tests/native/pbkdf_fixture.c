#include <CommonCrypto/CommonKeyDerivation.h>
#include <dlfcn.h>
#include <stdio.h>
#include <string.h>

typedef int (*pbkdf_fn)(CCPBKDFAlgorithm, const char *, size_t, const uint8_t *, size_t,
                        CCPseudoRandomAlgorithm, uint32_t, uint8_t *, size_t);

static int derive(pbkdf_fn fn, int unrelated, int invalid, uint8_t out[32]) {
  char key[32];
  uint8_t salt[16];
  memset(key, 0x11, sizeof(key));
  memset(salt, unrelated ? 0x23 : 0x22, sizeof(salt));
  return fn(invalid ? 999 : kCCPBKDF2, key, sizeof(key), salt, sizeof(salt),
            kCCPRFHmacAlgSHA512, 2, out, 32);
}

#ifdef WXKIT_FIXTURE_PLUGIN
int fixture_derive(uint8_t out[32]) {
  return derive(CCKeyDerivationPBKDF, 0, 0, out);
}
#else
int main(int argc, char **argv) {
  if (argc != 3) return 1;
  pbkdf_fn fn = CCKeyDerivationPBKDF;
  void *handle = NULL;
  int (*late)(uint8_t *) = NULL;
  if (strcmp(argv[1], "default") == 0) {
    fn = (pbkdf_fn)dlsym(RTLD_DEFAULT, "CCKeyDerivationPBKDF");
  } else if (strcmp(argv[1], "handle") == 0) {
    handle = dlopen("/usr/lib/libSystem.B.dylib", RTLD_NOW);
    if (!handle) return 2;
    fn = (pbkdf_fn)dlsym(handle, "CCKeyDerivationPBKDF");
  } else if (strcmp(argv[1], "late") == 0) {
    handle = dlopen(argv[2], RTLD_NOW);
    if (!handle) return 3;
    late = (int (*)(uint8_t *))dlsym(handle, "fixture_derive");
    if (!late) return 4;
  }
  if (!fn) return 5;
  // Calling twice also checks that a captured key is only emitted once.
  for (int i = 0; i < 2; ++i) {
    uint8_t out[32] = {0};
    int rc = late ? late(out) : derive(fn, strcmp(argv[1], "unrelated") == 0,
                                      strcmp(argv[1], "invalid") == 0, out);
    printf("%d:", rc);
    for (size_t j = 0; j < sizeof(out); ++j) printf("%02x", out[j]);
    puts("");
  }
  if (handle) dlclose(handle);
  return 0;
}
#endif
