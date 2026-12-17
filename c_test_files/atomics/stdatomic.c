#include <pthread.h>
#include <stdatomic.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

_Static_assert(ATOMIC_BOOL_LOCK_FREE == 2, "bool lock-free");
_Static_assert(ATOMIC_CHAR_LOCK_FREE == 2, "char lock-free");
_Static_assert(ATOMIC_SHORT_LOCK_FREE == 2, "short lock-free");
_Static_assert(ATOMIC_INT_LOCK_FREE == 2, "int lock-free");
_Static_assert(ATOMIC_LONG_LOCK_FREE == 2, "long lock-free");
_Static_assert(ATOMIC_LLONG_LOCK_FREE == 2, "llong lock-free");
_Static_assert(ATOMIC_POINTER_LOCK_FREE == 2, "pointer lock-free");
_Static_assert(__atomic_always_lock_free(1, 0), "1-byte always lock-free");
_Static_assert(__atomic_always_lock_free(2, 0), "2-byte always lock-free");
_Static_assert(__atomic_always_lock_free(4, 0), "4-byte always lock-free");
_Static_assert(__atomic_always_lock_free(8, 0), "8-byte always lock-free");
_Static_assert(!__atomic_always_lock_free(3, 0), "3-byte not lock-free");
_Static_assert(!__atomic_always_lock_free(16, 0), "16-byte not lock-free");

struct Pair4 { short a; short b; };
struct Big16 { long long a; long long b; };

#if defined(__STDC_VERSION__) && __STDC_VERSION__ < 202311L
static atomic_int g_fetch_add = ATOMIC_VAR_INIT(0);
#else
static atomic_int g_fetch_add = 0;
#endif
static atomic_int g_cas_count = 0;
static atomic_flag g_spin = ATOMIC_FLAG_INIT;
static int g_guarded = 0;

static int g_payload = 0;
static atomic_int g_ready = 0;

static void *mt_worker(void *arg) {
    (void)arg;
    for (int i = 0; i < 100000; i++) {
        atomic_fetch_add_explicit(&g_fetch_add, 1, memory_order_relaxed);
    }
    for (int i = 0; i < 50000; i++) {
        int exp = atomic_load_explicit(&g_cas_count, memory_order_relaxed);
        while (!atomic_compare_exchange_weak_explicit(
            &g_cas_count, &exp, exp + 1, memory_order_acq_rel, memory_order_relaxed)) {
        }
    }
    for (int i = 0; i < 10000; i++) {
        while (atomic_flag_test_and_set_explicit(&g_spin, memory_order_acquire)) {
        }
        g_guarded++;
        atomic_flag_clear_explicit(&g_spin, memory_order_release);
    }
    return NULL;
}

static void *publisher(void *arg) {
    (void)arg;
    g_payload = 123456;
    atomic_thread_fence(memory_order_release);
    atomic_store_explicit(&g_ready, 1, memory_order_release);
    return NULL;
}

int main(void) {
    int ok = 1;

    // Typedefs and atomic_init / kill_dependency / atomic_is_lock_free
    atomic_bool ab;
    atomic_init(&ab, 1);
    atomic_char ac = 5;
    atomic_short as = 10;
    atomic_uint au = 20;
    atomic_ulong aul = 30;
    atomic_llong all = 40;
    atomic_size_t asz = 50;
    atomic_intptr_t aip = 60;
    atomic_intmax_t aim = 70;
    if (!atomic_load(&ab) || atomic_load(&ac) != 5 || atomic_load(&as) != 10) ok = 0;
    if (atomic_load(&au) != 20 || atomic_load(&aul) != 30 || atomic_load(&all) != 40) ok = 0;
    if (atomic_load(&asz) != 50 || atomic_load(&aip) != 60 || atomic_load(&aim) != 70) ok = 0;
    if (kill_dependency(42) != 42) ok = 0;

    _Atomic struct Big16 big;
    if (!atomic_is_lock_free(&ab) || !atomic_is_lock_free(&ac)) ok = 0;
    if (!atomic_is_lock_free(&as) || !atomic_is_lock_free(&au) || !atomic_is_lock_free(&all)) ok = 0;
    if (atomic_is_lock_free(&big)) ok = 0;
    volatile size_t dyn_sz = 4;
    if (!__atomic_is_lock_free(dyn_sz, 0)) ok = 0;
    dyn_sz = 12;
    if (__atomic_is_lock_free(dyn_sz, 0)) ok = 0;

    // Explicit memory orders and runtime memory_order variable
    atomic_int x = 1;
    memory_order orders[6] = {
        memory_order_relaxed, memory_order_consume, memory_order_acquire,
        memory_order_release, memory_order_acq_rel, memory_order_seq_cst
    };
    atomic_store_explicit(&x, 10, memory_order_relaxed);
    if (atomic_load_explicit(&x, memory_order_relaxed) != 10) ok = 0;
    atomic_store_explicit(&x, 20, memory_order_release);
    if (atomic_load_explicit(&x, memory_order_acquire) != 20) ok = 0;
    if (atomic_load_explicit(&x, memory_order_consume) != 20) ok = 0;
    atomic_store_explicit(&x, 30, orders[5]);
    if (atomic_load_explicit(&x, orders[2]) != 30) ok = 0;
    if (atomic_exchange_explicit(&x, 40, memory_order_acq_rel) != 30) ok = 0;
    if (atomic_exchange(&x, 50) != 40) ok = 0;

    // Compare-exchange strong & weak (success + failure update of expected)
    int exp = 99;
    if (atomic_compare_exchange_strong(&x, &exp, 60)) ok = 0;
    if (exp != 50 || atomic_load(&x) != 50) ok = 0;
    if (!atomic_compare_exchange_strong(&x, &exp, 60)) ok = 0;
    if (exp != 50 || atomic_load(&x) != 60) ok = 0;

    // Fetch operations on integers and char* pointer
    atomic_uint_least16_t u16 = 0x00f0;
    if (atomic_fetch_add(&u16, 0x000f) != 0x00f0 || atomic_load(&u16) != 0x00ff) ok = 0;
    if (atomic_fetch_sub(&u16, 0x0005) != 0x00ff || atomic_load(&u16) != 0x00fa) ok = 0;
    if (atomic_fetch_and(&u16, 0x003f) != 0x00fa || atomic_load(&u16) != 0x003a) ok = 0;
    if (atomic_fetch_or(&u16, 0x0100) != 0x003a || atomic_load(&u16) != 0x013a) ok = 0;
    if (atomic_fetch_xor(&u16, 0x00ff) != 0x013a || atomic_load(&u16) != 0x01c5) ok = 0;

    char buf[8] = "abcdefg";
    _Atomic(char *) cp = &buf[1];
    char *old_cp = atomic_fetch_add(&cp, 3);
    if (old_cp != &buf[1] || atomic_load(&cp) != &buf[4]) ok = 0;
    old_cp = atomic_fetch_sub(&cp, 2);
    if (old_cp != &buf[4] || atomic_load(&cp) != &buf[2]) ok = 0;

    // Float, double, and 4-byte struct via <stdatomic.h>
    _Atomic float af = 1.5f;
    atomic_store(&af, 2.5f);
    if (atomic_exchange(&af, 3.5f) != 2.5f) ok = 0;
    float expf = 3.5f;
    if (!atomic_compare_exchange_strong(&af, &expf, 4.5f) || atomic_load(&af) != 4.5f) ok = 0;

    _Atomic struct Pair4 ap4;
    atomic_init(&ap4, ((struct Pair4){ 1, 2 }));
    struct Pair4 v4 = atomic_load(&ap4);
    if (v4.a != 1 || v4.b != 2) ok = 0;
    struct Pair4 old4 = atomic_exchange(&ap4, ((struct Pair4){ 3, 4 }));
    if (old4.a != 1 || old4.b != 2) ok = 0;
    struct Pair4 exp4 = { 3, 4 };
    if (!atomic_compare_exchange_strong(&ap4, &exp4, ((struct Pair4){ 5, 6 }))) ok = 0;
    v4 = atomic_load(&ap4);
    if (v4.a != 5 || v4.b != 6) ok = 0;

    // Generic __atomic_* forms, *_fetch, nand, signal fence, and __sync_*
    int g = 10, in = 25, out = 0, gexp = 25, gdes = 40;
    __atomic_store(&g, &in, __ATOMIC_SEQ_CST);
    __atomic_load(&g, &out, __ATOMIC_ACQUIRE);
    if (out != 25) ok = 0;
    if (!__atomic_compare_exchange(&g, &gexp, &gdes, 0, __ATOMIC_SEQ_CST, __ATOMIC_RELAXED)) ok = 0;
    int in2 = 77;
    __atomic_exchange(&g, &in2, &out, __ATOMIC_SEQ_CST);
    if (out != 40 || __atomic_load_n(&g, __ATOMIC_RELAXED) != 77) ok = 0;

    unsigned int u = 0x0fu;
    if (__atomic_add_fetch(&u, 0x10u, __ATOMIC_SEQ_CST) != 0x1fu) ok = 0;
    if (__atomic_sub_fetch(&u, 0x05u, __ATOMIC_SEQ_CST) != 0x1au) ok = 0;
    if (__atomic_and_fetch(&u, 0x0fu, __ATOMIC_SEQ_CST) != 0x0au) ok = 0;
    if (__atomic_or_fetch(&u, 0xf0u, __ATOMIC_SEQ_CST) != 0xfau) ok = 0;
    if (__atomic_xor_fetch(&u, 0x0fu, __ATOMIC_SEQ_CST) != 0xf5u) ok = 0;
    unsigned char b = 0x0fu;
    if (__atomic_fetch_nand(&b, 0x3cu, __ATOMIC_SEQ_CST) != 0x0fu || b != (unsigned char)~0x0cu) ok = 0;
    if (__atomic_nand_fetch(&b, 0xffu, __ATOMIC_SEQ_CST) != 0x0cu) ok = 0;

    atomic_signal_fence(memory_order_acq_rel);
    (atomic_thread_fence)(memory_order_seq_cst);
    (atomic_signal_fence)(memory_order_seq_cst);

    // Legacy __sync_* family
    int sv = 10;
    if (__sync_fetch_and_add(&sv, 5) != 10 || sv != 15) ok = 0;
    if (__sync_sub_and_fetch(&sv, 3) != 12 || sv != 12) ok = 0;
    if (__sync_val_compare_and_swap(&sv, 12, 20) != 12 || sv != 20) ok = 0;
    if (!__sync_bool_compare_and_swap(&sv, 20, 30) || sv != 30) ok = 0;
    if (__sync_bool_compare_and_swap(&sv, 99, 40) || sv != 30) ok = 0;
    if (__sync_lock_test_and_set(&sv, 1) != 30 || sv != 1) ok = 0;
    __sync_lock_release(&sv);
    if (sv != 0) ok = 0;
    __sync_synchronize();

    // Multi-threaded: 4 workers + 1 release/acquire publisher
    pthread_t th[4], pub;
    for (int i = 0; i < 4; i++) {
        if (pthread_create(&th[i], NULL, mt_worker, NULL) != 0) ok = 0;
    }
    if (pthread_create(&pub, NULL, publisher, NULL) != 0) ok = 0;
    while (!atomic_load_explicit(&g_ready, memory_order_acquire)) {
    }
    atomic_thread_fence(memory_order_acquire);
    int seen_payload = g_payload;
    if (pthread_join(pub, NULL) != 0) ok = 0;
    for (int i = 0; i < 4; i++) {
        if (pthread_join(th[i], NULL) != 0) ok = 0;
    }

    int c_add = atomic_load(&g_fetch_add);
    int c_cas = atomic_load(&g_cas_count);
    if (c_add != 400000 || c_cas != 200000 || g_guarded != 40000 || seen_payload != 123456) ok = 0;
    printf("ok=%d add=%d cas=%d spin=%d pub=%d\n", ok, c_add, c_cas, g_guarded, seen_payload);
    return ok ? 0 : 1;
}
