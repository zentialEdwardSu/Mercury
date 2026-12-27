// Exercise the same binding used by the glibc subprocess without writing a
// KPM database or touching the network.
#define main desktop_entry
#include "main.c"
#undef main
#include <assert.h>

static KVersion local = {1, 1, 14}, manager = {0, 2, 4};
static char *source;
static KRepo repository = {.id = "mercury", .url = MERCURY_INDEX};
static KArtifact artifact = {"mercury", "mercury",
    MERCURY_RELEASES "/download/v2.0.0/mercury_2.0.0_kindlehf.kpkg", {2, 0, 0}};
static size_t matches = 1, dependencies, refreshes, installs;
static bool failed;

static int get_installed(KContext *ctx, const char *id, KInstalled *item) {
  (void)ctx;
  if (!strcmp(id, "kpm")) {
    *item = (KInstalled){.id = "kpm", .version = manager};
  } else {
    assert(!strcmp(id, "mercury"));
    *item = (KInstalled){.id = "mercury", .repository = source, .version = local};
  }
  return 0;
}
static int get_repo(KContext *ctx, const char *id, KRepo *item) {
  (void)ctx;
  assert(!strcmp(id, "mercury"));
  *item = repository;
  return 0;
}
static int refresh(KContext *ctx, KIO *io) {
  (void)ctx;
  (void)io;
  ++refreshes;
  return 0;
}
static int packages(KContext *ctx, const char *id, size_t *count, struct IndexedPackage **out) {
  (void)ctx;
  assert(!out && !strcmp(id, "mercury"));
  *count = matches;
  return 0;
}
static int artifacts(KContext *ctx, const char *repo, const char *id, size_t *n, KArtifact **out) {
  (void)ctx;
  assert(!strcmp(id, "mercury") && !strcmp(repo, "mercury"));
  *n = 1;
  *out = &artifact;
  return 0;
}
static int deps(KContext *ctx, const char *repo, const char *id, const char *url, size_t *n,
                struct ArtifactDependency **out) {
  (void)ctx;
  assert(!out && !strcmp(id, "mercury") && !strcmp(repo, "mercury"));
  assert(!strcmp(url, artifact.url));
  *n = dependencies;
  return 0;
}
static int install_one(KContext *ctx, size_t count, KTarget *targets, KIO *io) {
  (void)ctx;
  assert(count == 1 && !strcmp(targets->repository, "mercury") && !strcmp(targets->id, "mercury"));
  assert(same_version(*targets->version, artifact.version));
  assert(!strcmp(getenv("MERCURY_UPDATE_VERSION"), "2.0.0"));
  assert(io->confirm("Proceed?"));
  ++installs;
  if (failed)
    return 1;
  source = "mercury";
  local = *targets->version;
  return 0;
}
static void free_item(KInstalled *item) { (void)item; }
static void free_repo(KRepo *repo) { (void)repo; }
static void free_list(size_t n, KArtifact *list) { (void)n; (void)list; }

int main(void) {
  struct kpm_api api = {
    .GetInstalledPackage = get_installed, .FreeInstalledPackage = free_item,
    .GetRepository = get_repo, .FreeRepository = free_repo, .UpdateIndex = refresh,
    .GetPackages = packages, .ListPackageArtifacts = artifacts,
    .FreeIndexedArtifactList = free_list, .ListArtifactDependencies = deps,
    .InstallPackages = install_one
  };
  KContext ctx = {0};
#define RUN(apply) run_kpm(&api, &ctx, apply, "1.1.14", "2.0.0")
  assert(!RUN(false) && refreshes == 1 && installs == 0);
  assert(run_kpm(&api, &ctx, true, "1.1.14", "1.1.13") == 20);
  assert(run_kpm(&api, &ctx, true, "1.1.14", "02.0.0") == 20);
  manager.patch = 5;
  assert(RUN(true) == 20);
  manager.patch = 4;
  repository.url = "https://other.example/manifest.v2.json";
  assert(RUN(true) == 21);
  repository.url = MERCURY_INDEX;
  source = "other";
  assert(RUN(true) == 21);
  source = "mercury";
  matches = 2;
  assert(RUN(true) == 21);
  matches = 1;
  ++dependencies;
  assert(RUN(true) == 21);
  --dependencies;
  ++artifact.version.minor;
  assert(RUN(true) == 21);
  --artifact.version.minor;
  char *url = artifact.url;
  artifact.url = "file:///tmp/other.kpkg";
  assert(RUN(true) == 21);
  artifact.url = url;
  unsetenv("MERCURY_UPDATE_SHA256");
  assert(RUN(true) == 20 && !installs);
  assert(!setenv("MERCURY_UPDATE_SHA256",
                 "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef", 1));
  failed = true;
  assert(RUN(true) == 22 && installs == 1 && local.major == 1);
  failed = false;
  assert(!RUN(true) && installs == 2 && refreshes == 1 && local.major == 2);
  assert(RUN(true) == 21 && installs == 2);
  puts("PASS KPM source, version, digest, dependencies, failure and exact single-package upgrade");
  return 0;
}
