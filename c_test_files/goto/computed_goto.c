#include <stddef.h>
#include <stdio.h>

/* Basic label addresses, ternary selection, and computed goto */
static int basic(int x) {
    int base = 100;
    void *p = x == 0 ? &&l0 : x == 1 ? &&l1 : &&l2;
    goto *p;
l0:
    return base + 1;
l1:
    return base + 2;
l2:
    return base + 3;
}

/* Threaded bytecode interpreter using a static table of label addresses */
static int run_vm(const int *ops) {
    static void *const dispatch[] = { &&op_add, &&op_sub, &&op_mul, &&op_halt };
    int acc = 2;
    int pc = 0;
    goto *dispatch[ops[pc++]];
op_add:
    acc += ops[pc++];
    goto *dispatch[ops[pc++]];
op_sub:
    acc -= ops[pc++];
    goto *dispatch[ops[pc++]];
op_mul:
    acc *= ops[pc++];
    goto *dispatch[ops[pc++]];
op_halt:
    return acc;
}

/* Relative jump tables via label differences (64-bit, 32-bit, struct, negated, +offset) */
struct RelEntry {
    void *base;
    ptrdiff_t delta;
    int delta32;
};

static int rel_dispatch(int idx) {
    static const ptrdiff_t offs64[] = {
        &&r0 - &&r0,
        &&r1 - &&r0,
        &&r2 - &&r0,
    };
    static const int offs32[] = {
        (int)(&&r0 - &&r0),
        (int)(&&r1 - &&r0),
        (int)(&&r2 - &&r0),
    };
    static const struct RelEntry tab[] = {
        { &&r0, &&r1 - &&r0, (int)(&&r2 - &&r0) },
        { &&r1, &&r0 - &&r1, (int)((&&r2 - &&r1) + 0) },
    };
    if (idx < 3) {
        goto *((char *)&&r0 + offs64[idx]);
    }
    if (idx < 6) {
        goto *((char *)&&r0 + offs32[idx - 3]);
    }
    if (idx == 6) {
        goto *((char *)tab[0].base + tab[0].delta);
    }
    if (idx == 7) {
        goto *((char *)tab[0].base + tab[0].delta32);
    }
    goto *((char *)tab[1].base + tab[1].delta);
r0:
    return 10;
r1:
    return 20;
r2:
    return 30;
}

/* Untaken computed goto with zero targets, dead address-taken label, typeof(&&L) */
static int edge_cases(void) {
    void *p = 0;
    if (p) {
        goto *p;
    }
    static void *dead_ptr = &&dead;
    int ok = 0;
    if (dead_ptr != 0) {
        ok += 1;
    }
    if (_Generic(&&dead, void *: 1, default: 0)) {
        ok += 2;
    }
    if (_Generic(&&dead - &&dead, ptrdiff_t: 1, default: 0)) {
        ok += 4;
    }
    if (&&dead ? 1 : 0) {
        ok += 8;
    }
    if (sizeof(&&dead) == sizeof(void *)) {
        ok += 16;
    }
    return ok;
dead:
    return -1;
}

/* Computed goto inside a loop modifying locals across indirect jumps */
static int loop_state_machine(int n) {
    void *targets[2] = { &&even, &&odd };
    int sum = 0;
    int i = 0;
    while (i < n) {
        goto *targets[i & 1];
    even:
        sum += i * 2;
        goto next;
    odd:
        sum += i * 3 + 1;
    next:
        i++;
    }
    return sum;
}

int main(void) {
    int ops[] = { 0, 5, 2, 3, 1, 4, 0, 10, 3 };
    printf("basic=%d,%d,%d\n", basic(0), basic(1), basic(2));
    printf("vm=%d\n", run_vm(ops));
    printf("rel=%d,%d,%d,%d,%d,%d,%d,%d,%d\n", rel_dispatch(0), rel_dispatch(1), rel_dispatch(2),
           rel_dispatch(3), rel_dispatch(4), rel_dispatch(5), rel_dispatch(6), rel_dispatch(7),
           rel_dispatch(8));
    printf("edge=%d\n", edge_cases());
    printf("sm=%d\n", loop_state_machine(10));
    return 0;
}
