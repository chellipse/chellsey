/* Real multi-threaded test including both <pthread.h> and <threads.h>
   (unblocked by `__attribute__((__aligned__))`): exercises pthread_create/join,
   pthread_mutex, pthread_once, thrd_create/join, mtx_lock, call_once, tss with
   destructor, and `_Thread_local` (initialized, uninitialized, static, aligned). */
#include <pthread.h>
#include <stdint.h>
#include <threads.h>

static _Thread_local int tl_init = 10;
static _Thread_local int tl_zero;
_Thread_local long tl_aligned __attribute__((aligned(64))) = 100;

static pthread_mutex_t p_mtx = PTHREAD_MUTEX_INITIALIZER;
static pthread_once_t p_once = PTHREAD_ONCE_INIT;
static int p_once_count = 0;
static int p_sum = 0;
static void p_once_fn(void) { p_once_count += 1; }

struct PArg { int id, result, ok; };

static int bump_blk(int d) {
    static _Thread_local int blk = 3;
    blk += d;
    return blk;
}

static void *p_worker(void *arg) {
    struct PArg *a = (struct PArg *)arg;
    pthread_once(&p_once, p_once_fn);
    a->ok = (tl_init == 10 && tl_zero == 0 && tl_aligned == 100
             && (((uintptr_t)&tl_aligned & 63) == 0));
    tl_init += a->id;
    tl_zero += a->id * 10;
    tl_aligned += a->id * 3;
    a->result = tl_init + tl_zero + (int)tl_aligned + bump_blk(a->id);
    pthread_mutex_lock(&p_mtx);
    p_sum += a->id;
    pthread_mutex_unlock(&p_mtx);
    return a;
}

static mtx_t c_mtx;
static once_flag c_once = ONCE_FLAG_INIT;
static tss_t c_tss;
static int c_once_count = 0;
static int c_sum = 0;
static int c_dtor_sum = 0;
static void c_once_fn(void) { c_once_count += 1; }
static void c_dtor(void *p) {
    mtx_lock(&c_mtx);
    c_dtor_sum += *(int *)p;
    mtx_unlock(&c_mtx);
}

struct CArg { int id, got; };

static int c_worker(void *arg) {
    struct CArg *a = (struct CArg *)arg;
    call_once(&c_once, c_once_fn);
    if (tss_set(c_tss, &a->id) != thrd_success) return 1;
    if (tss_get(c_tss) != &a->id) return 2;
    a->got = a->id * 100 + tl_init;
    mtx_lock(&c_mtx);
    c_sum += a->id;
    mtx_unlock(&c_mtx);
    return 0;
}

int main(void) {
    int fails = 0;
    tl_init = 999;

    pthread_t pth[4];
    struct PArg pargs[4];
    for (int i = 0; i < 4; i++) {
        pargs[i] = (struct PArg){ i + 1, 0, 0 };
        if (pthread_create(&pth[i], NULL, p_worker, &pargs[i]) != 0) return 1;
    }
    for (int i = 0; i < 4; i++) {
        void *ret = NULL;
        if (pthread_join(pth[i], &ret) != 0 || ret != &pargs[i]) fails += 1;
        int id = i + 1;
        int want = (10 + id) + (id * 10) + (100 + id * 3) + (3 + id);
        if (!pargs[i].ok || pargs[i].result != want) fails += 1;
    }
    if (p_once_count != 1 || p_sum != 10 || tl_init != 999) fails += 1;

    if (mtx_init(&c_mtx, mtx_plain) != thrd_success) return 2;
    if (tss_create(&c_tss, c_dtor) != thrd_success) return 3;
    thrd_t cth[4];
    struct CArg cargs[4];
    for (int i = 0; i < 4; i++) {
        cargs[i] = (struct CArg){ i + 1, 0 };
        if (thrd_create(&cth[i], c_worker, &cargs[i]) != thrd_success) return 4;
    }
    for (int i = 0; i < 4; i++) {
        int res = -1;
        if (thrd_join(cth[i], &res) != thrd_success || res != 0) fails += 1;
        if (cargs[i].got != (i + 1) * 100 + 10) fails += 1;
    }
    tss_delete(c_tss);
    mtx_destroy(&c_mtx);
    if (c_once_count != 1 || c_sum != 10 || c_dtor_sum != 10) fails += 1;
    return fails;
}
