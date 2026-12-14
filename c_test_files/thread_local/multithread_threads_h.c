// Real multi-threaded test via C11 <threads.h> (also exercises the
// `thread_local` macro in C11/C17 and keyword in C23).

#include <threads.h>

enum { NTHREADS = 4 };

struct State {
    int a;
    long b;
};

int shared_const = 500;

thread_local int tl_init = 42;
thread_local int tl_zero;
thread_local struct State tl_state = { 3, 1000L };
thread_local int *tl_ptr = &shared_const;
thread_local long tl_arr[4];

struct WorkerCtx {
    int id;
    int init_ok;
    int final_sum;
    int local_sum;
    void *addr_init;
    void *addr_zero;
};

static int bump_local_tls(int delta) {
    static thread_local int local_init = 7;
    static thread_local int local_zero;
    local_init += delta;
    local_zero += delta * 2;
    return local_init + local_zero;
}

static int worker(void *arg) {
    struct WorkerCtx *ctx = (struct WorkerCtx *)arg;
    int ok = 1;
    if (tl_init != 42) ok = 0;
    if (tl_zero != 0) ok = 0;
    if (tl_state.a != 3 || tl_state.b != 1000L) ok = 0;
    if (tl_ptr != &shared_const || *tl_ptr != 500) ok = 0;
    for (int i = 0; i < 4; i++) {
        if (tl_arr[i] != 0) ok = 0;
    }

    int id = ctx->id;
    tl_init += id * 10;
    tl_zero = id * 100;
    tl_state.a += id;
    tl_state.b += id * 1000L;
    tl_arr[id] = id + 1;

    int l1 = bump_local_tls(id + 1);
    int l2 = bump_local_tls(1);

    ctx->init_ok = ok;
    ctx->final_sum = tl_init + tl_zero + tl_state.a + (int)tl_state.b + (int)tl_arr[id];
    ctx->local_sum = l1 + l2;
    ctx->addr_init = (void *)&tl_init;
    ctx->addr_zero = (void *)&tl_zero;
    return 0;
}

int main(void) {
    // Mutate main thread's TLS before spawning workers; new threads must still
    // see the original .tdata/.tbss initial values.
    tl_init = 999;
    tl_zero = 888;
    tl_state.a = 77;
    tl_arr[0] = 66;
    int main_local = bump_local_tls(10);

    thrd_t threads[NTHREADS];
    struct WorkerCtx ctx[NTHREADS];
    for (int i = 0; i < NTHREADS; i++) {
        ctx[i].id = i;
        ctx[i].init_ok = 0;
        ctx[i].final_sum = 0;
        ctx[i].local_sum = 0;
        ctx[i].addr_init = 0;
        ctx[i].addr_zero = 0;
        if (thrd_create(&threads[i], worker, &ctx[i]) != thrd_success) return 1;
    }
    for (int i = 0; i < NTHREADS; i++) {
        int res = -1;
        if (thrd_join(threads[i], &res) != thrd_success || res != 0) return 2;
    }

    // Main thread's own TLS must remain undisturbed.
    if (tl_init != 999 || tl_zero != 888 || tl_state.a != 77 || tl_arr[0] != 66) return 3;
    if (main_local != 37) return 4;

    void *main_init_addr = (void *)&tl_init;
    void *main_zero_addr = (void *)&tl_zero;
    for (int i = 0; i < NTHREADS; i++) {
        if (!ctx[i].init_ok) return 10 + i;
        int want_final = (42 + i * 10) + (i * 100) + (3 + i) + (1000 + i * 1000) + (i + 1);
        if (ctx[i].final_sum != want_final) return 20 + i;
        // l1 = 7 + (i+1) + 2*(i+1) = 7 + 3*(i+1)
        // l2 = 7 + (i+2) + 2*(i+2) = 7 + 3*(i+2)
        int want_local = (7 + 3 * (i + 1)) + (7 + 3 * (i + 2));
        if (ctx[i].local_sum != want_local) return 30 + i;
        if (ctx[i].addr_init == main_init_addr || ctx[i].addr_zero == main_zero_addr)
            return 40 + i;
        for (int j = i + 1; j < NTHREADS; j++) {
            if (ctx[i].addr_init == ctx[j].addr_init) return 50;
            if (ctx[i].addr_zero == ctx[j].addr_zero) return 51;
        }
    }
    return 0;
}
