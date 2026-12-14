// Real multi-threaded test via POSIX pthread_create / pthread_join (provided
// directly by glibc libc.so.6; <pthread.h> itself currently hits TBD GNU
// attributes __aligned__ and __weak__).

typedef unsigned long pthread_t;
int pthread_create(pthread_t *thread, const void *attr, void *(*start)(void *), void *arg);
int pthread_join(pthread_t thread, void **retval);

enum { NTHREADS = 4 };

static _Thread_local long tl_base = 1000;
static _Thread_local long tl_accum;

struct Arg {
    int id;
    void *tls_addr;
    long seen_initial_base;
    long seen_initial_accum;
};

static void *run_worker(void *p) {
    struct Arg *a = (struct Arg *)p;
    a->seen_initial_base = tl_base;
    a->seen_initial_accum = tl_accum;
    a->tls_addr = (void *)&tl_base;

    for (int step = 1; step <= 10; step++) {
        tl_base += a->id;
        tl_accum += step;
    }
    return (void *)(tl_base + tl_accum);
}

int main(void) {
    // Modify main's TLS first to confirm workers start with fresh initial values.
    tl_base = -5;
    tl_accum = -9;

    pthread_t tids[NTHREADS];
    struct Arg args[NTHREADS];
    for (int i = 0; i < NTHREADS; i++) {
        args[i].id = i + 1;
        args[i].tls_addr = 0;
        args[i].seen_initial_base = 0;
        args[i].seen_initial_accum = -1;
        if (pthread_create(&tids[i], 0, run_worker, &args[i]) != 0) return 1;
    }

    for (int i = 0; i < NTHREADS; i++) {
        void *ret = 0;
        if (pthread_join(tids[i], &ret) != 0) return 2;
        if (args[i].seen_initial_base != 1000 || args[i].seen_initial_accum != 0) return 3;
        long expected = (1000L + 10L * (i + 1)) + 55L;
        if ((long)ret != expected) return 4;
        if (args[i].tls_addr == (void *)&tl_base) return 5;
        for (int j = i + 1; j < NTHREADS; j++) {
            if (args[i].tls_addr == args[j].tls_addr) return 6;
        }
    }

    if (tl_base != -5 || tl_accum != -9) return 7;
    return 0;
}
