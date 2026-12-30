// libkpm 0.2.4, https://github.com/KindleModding/KPM/tree/main/src/include/kpm.
// This runs in a separate process before GTK loads. The static musl service
// cannot load the firmware's glibc library. Keep this binding to the public ABI.
#pragma once
#include <fcntl.h>

#define MERCURY_RELEASES "https://github.com/zentialEdwardSu/Mercury/releases"
#define MERCURY_INDEX MERCURY_RELEASES "/latest/download/manifest.v2.json"
#define KPM_ROOT "/mnt/us/kmc/kpm"
#define LIBKPM "/var/local/kmc/kindlehf/lib/libkpm.so"

typedef struct { unsigned major, minor, patch; } KVersion;
typedef struct { void *db; char *database, *packages; int connections; } KContext;
typedef struct { char *id, *url, *name, *description; } KRepo;
typedef struct { char *repository, *id, *url; KVersion version; } KArtifact;
typedef struct {
  char *id, *repository, *name, *author, *description;
  KVersion version;
  bool dependency;
} KInstalled;
typedef struct { char *repository, *id; KVersion *version; } KTarget;
typedef struct {
  void (*log)(int, const char *, ...);
  void (*stream)(char);
  void (*progress)(unsigned, const char *, ...);
  bool (*confirm)(const char *, ...);
} KIO;

struct IndexedPackage;
struct ArtifactDependency;
#define KPM_API(X) \
  X(int, Initialise, (KContext *)) \
  X(void, Cleanup, (KContext *)) \
  X(int, GetInstalledPackage, (KContext *, const char *, KInstalled *)) \
  X(void, FreeInstalledPackage, (KInstalled *)) \
  X(int, GetRepository, (KContext *, const char *, KRepo *)) \
  X(void, FreeRepository, (KRepo *)) \
  X(int, UpdateIndex, (KContext *, KIO *)) \
  X(int, GetPackages, (KContext *, const char *, size_t *, struct IndexedPackage **)) \
  X(int, ListPackageArtifacts, (KContext *, const char *, const char *, size_t *, KArtifact **)) \
  X(void, FreeIndexedArtifactList, (size_t, KArtifact *)) \
  X(int, ListArtifactDependencies, (KContext *, const char *, const char *, const char *, size_t *, struct ArtifactDependency **)) \
  X(int, InstallPackages, (KContext *, size_t, KTarget *, KIO *))
struct kpm_api {
#define FN(result, name, args) result (*name) args;
  KPM_API(FN)
#undef FN
};

static void quiet_log(int level, const char *fmt, ...) { (void)level; (void)fmt; }
static void quiet_stream(char c) { (void)c; }
static void quiet_progress(unsigned n, const char *fmt, ...) { (void)n; (void)fmt; }
static bool accept_package(const char *fmt, ...) { (void)fmt; return true; }

static bool parse_version(const char *s, KVersion *out) {
  if (strlen(s) > 12 || strspn(s, "0123456789.") != strlen(s) ||
      sscanf(s, "%4u.%3u.%3u", &out->major, &out->minor, &out->patch) != 3)
    return false;
  char normalized[32];
  snprintf(normalized, sizeof normalized, "%u.%u.%u", out->major, out->minor, out->patch);
  return !strcmp(normalized, s);
}
static bool same_version(KVersion a, KVersion b) {
  return a.major == b.major && a.minor == b.minor && a.patch == b.patch;
}
static bool installed(struct kpm_api *api, KContext *ctx, const char *key, KVersion required,
                      bool allow_local) {
  KInstalled item = {0};
  if (api->GetInstalledPackage(ctx, key, &item))
    return false;
  bool ok = item.id && !strcmp(item.id, key) && same_version(item.version, required) &&
            (strcmp(key, "mercury") || (item.repository ? !strcmp(item.repository, "mercury") : allow_local));
  api->FreeInstalledPackage(&item);
  return ok;
}

static int run_kpm(struct kpm_api *api, KContext *ctx, bool apply,
                   const char *current, const char *version) {
  KVersion from, to;
  if (!parse_version(current, &from) || !parse_version(version, &to) ||
      to.major * 1000000ULL + to.minor * 1000 + to.patch <=
      from.major * 1000000ULL + from.minor * 1000 + from.patch ||
      !installed(api, ctx, "kpm", (KVersion){0, 2, 4}, false))
    return 20;
  KRepo repo = {0};
  if (api->GetRepository(ctx, "mercury", &repo))
    return 21;
  bool trusted = repo.id && !strcmp(repo.id, "mercury") && repo.url && !strcmp(repo.url, MERCURY_INDEX);
  api->FreeRepository(&repo);
  KIO io = {quiet_log, quiet_stream, quiet_progress, accept_package};
  if (!trusted || !installed(api, ctx, "mercury", from, true))
    return 21;
  if (!apply && api->UpdateIndex(ctx, &io))
    return 20;

  // The approved source has one dependency-free package and one exact URL.
  // Reject duplicate IDs, stale indexes, unexpected versions and extra files.
  size_t count = 0;
  KArtifact *items = NULL;
  if (api->GetPackages(ctx, "mercury", &count, NULL) || count != 1 ||
      api->ListPackageArtifacts(ctx, "mercury", "mercury", &count, &items))
    return 21;
  char expected[256];
  snprintf(expected, sizeof expected, MERCURY_RELEASES "/download/v%s/mercury_%s_kindlehf.kpkg",
           version, version);
  size_t deps = 0;
  bool valid = count == 1 && items && items->id && !strcmp(items->id, "mercury") &&
      items->repository && !strcmp(items->repository, "mercury") &&
      items->url && !strcmp(items->url, expected) &&
      same_version(items->version, to) &&
      !api->ListArtifactDependencies(ctx, "mercury", "mercury", expected, &deps, NULL) && !deps;
  api->FreeIndexedArtifactList(count, items);
  if (!valid)
    return 21;
  if (!apply)
    return 0;

  const char *digest = getenv("MERCURY_UPDATE_SHA256");
  if (!digest || strlen(digest) != 64 || strspn(digest, "0123456789abcdef") != 64 ||
      setenv("MERCURY_UPDATE_VERSION", version, 1))
    return 20;
  KTarget target = {"mercury", "mercury", &to};
  return api->InstallPackages(ctx, 1, &target, &io) || !installed(api, ctx, "mercury", to, false)
      ? 22 : 0;
}

static int kpm_bridge(bool apply, const char *current, const char *version) {
  // An older uninstall hook might remove the running installation on upgrade.
  static const char marker[] = "mercury/kindlehf\n";
  char identity[sizeof marker];
  int file = open(KPM_ROOT "/packages/mercury/.installed", O_RDONLY | O_NOFOLLOW | O_NONBLOCK);
  if (file < 0)
    return 21;
  ssize_t len = read(file, identity, sizeof identity);
  close(file);
  if (len != (ssize_t)(sizeof marker - 1) || memcmp(marker, identity, sizeof marker - 1))
    return 21;
  if (access(KPM_ROOT "/kpm.db", R_OK | W_OK) != 0)
    return 20;
  struct kpm_api api;
  void *lib = load_library(LIBKPM);
  if (!lib)
    return 20;
#define RESOLVE(result, name, args) if (!load_symbol(lib, "KPM_" #name, &api.name)) { dlclose(lib); return 20; }
  KPM_API(RESOLVE)
#undef RESOLVE
  KContext ctx = {NULL, KPM_ROOT "/kpm.db", KPM_ROOT "/packages", 1};
  if (api.Initialise(&ctx) || !ctx.db)
    return 20;
  int status = run_kpm(&api, &ctx, apply, current, version);
  api.Cleanup(&ctx);
  dlclose(lib);
  return status;
}
#undef KPM_API
