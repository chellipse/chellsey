// std: c17
// <threads.h> and <stdatomic.h> together: worker threads bump a shared
// counter with atomic_fetch_add, guard a plain counter with an atomic_flag
// spinlock, and keep a running maximum with a compare-exchange loop. The
// results do not depend on the interleaving, and the program is clean
// under -fsanitize=thread (checked with thrd_create/thrd_join mapped onto
// pthreads: libtsan does not intercept glibc's thrd_create).
#include <stdatomic.h>
#include <stdio.h>
#include <threads.h>

enum { WORKERS = 4, ROUNDS = 5000 };

static atomic_long counter;
static atomic_flag lock = ATOMIC_FLAG_INIT;
static long guarded;
static atomic_int maximum = ATOMIC_VAR_INIT(-1);
static _Atomic unsigned long long mixed;

static void spin_lock(void) {
    while (atomic_flag_test_and_set_explicit(&lock, memory_order_acquire))
        ;
}

static void spin_unlock(void) {
    atomic_flag_clear_explicit(&lock, memory_order_release);
}

static void raise_max(int v) {
    int cur = atomic_load_explicit(&maximum, memory_order_relaxed);
    while (cur < v && !atomic_compare_exchange_weak(&maximum, &cur, v))
        ;
}

static int work(void *arg) {
    int id = *(int *)arg;
    for (int i = 0; i < ROUNDS; i++) {
        atomic_fetch_add(&counter, 1);
        spin_lock();
        guarded += id + 1;
        spin_unlock();
        raise_max((i * 7 + id * 13) % 9973);
        mixed ^= (unsigned long long)(i + 1) << (id * 8);
    }
    return id * 10;
}

int main(void) {
    thrd_t t[WORKERS];
    int ids[WORKERS];
    for (int i = 0; i < WORKERS; i++) {
        ids[i] = i;
        if (thrd_create(&t[i], work, &ids[i]) != thrd_success) {
            puts("thrd_create failed");
            return 1;
        }
    }
    int results = 0;
    for (int i = 0; i < WORKERS; i++) {
        int r;
        thrd_join(t[i], &r);
        results += r;
    }
    printf("counter %ld\n", atomic_load(&counter));
    printf("guarded %ld\n", guarded);
    printf("maximum %d\n", atomic_load(&maximum));
    printf("mixed %llx\n", atomic_load(&mixed));
    printf("results %d\n", results);
    return 0;
}
