#include <stdint.h>
#include <stdio.h>

static int global_x = 100;

static inline __attribute__((always_inline)) int add_imm_inline(int v, int k) {
    int out;
    __asm__ inline(
        "movl %[in], %[out]\n"
        "addl %[k], %[out]\n"
        "jmp .Lskip%=\n"
        ".Lskip%=:\n"
        : [out] "=&r"(out)
        : [in] "r"(v), [k] "ri"(k));
    return out;
}

static uint64_t mul_hi(uint64_t a, uint64_t b, uint64_t *lo_out) {
    uint64_t lo, hi;
    asm("mulq %[b]" : "=a"(lo), "=d"(hi) : "a"(a), [b] "r"(b));
    *lo_out = lo;
    return hi;
}

static int atomic_inc(int *p, int delta) {
    int old = delta;
    asm volatile("lock xaddl %0, %1" : "+r"(old), "+m"(*p) :: "memory", "cc");
    return old;
}

static int cas32(int *p, int expected, int desired) {
    int prev = expected;
    unsigned char ok;
    asm volatile("lock cmpxchgl %3, %1\nsete %2"
                 : "+a"(prev), "+m"(*p), "=q"(ok)
                 : "r"(desired)
                 : "memory", "cc");
    return ok ? prev : -1;
}

static double sse_fma_like(double a, double b, double c) {
    double r = a;
    asm("mulsd %2, %0\naddsd %1, %0" : "+x"(r) : "x"(c), "x"(b));
    return r;
}

static int callee_saved_clobber(int a, int b) {
    int r;
    asm("movl %1, %%ebx\naddl %2, %%ebx\nmovl %%ebx, %0"
        : "=r"(r)
        : "r"(a), "r"(b)
        : "rbx", "r12", "r13", "r14", "r15", "cc");
    return r;
}

int main(void) {
    // Basic output/input, tied operand, named operands, earlyclobber
    int a = 15, b = 27, sum = 0;
    asm("leal (%q1, %q2, 1), %0" : "=r"(sum) : "r"(a), "r"(b));

    int tied = 10;
    asm("addl %1, %0" : "=r"(tied) : "r"(32), "0"(tied));

    int inout = 5;
    asm("imull $3, %0, %0" : "+r"(inout));

    // Fixed regs: shift by %cl, mulq -> rdx:rax
    int sh = 1;
    asm("shll %%cl, %0" : "+r"(sh) : "c"(4));

    uint64_t lo = 0;
    uint64_t hi = mul_hi(0x100000000ULL, 0x200000003ULL, &lo);

    // Memory operands (local, global, pointer)
    int mem_v = 7;
    asm("addl $5, %0" : "+m"(mem_v));
    asm("addl $23, %0" : "+m"(global_x));

    int ptr_v = 40;
    int old_v = atomic_inc(&ptr_v, 6);
    int cas_ok = cas32(&ptr_v, 46, 99);

    // Modifiers: %q/%k/%w/%b/%h/%c/%n/%z/%= and dialect %{att|intel%}
    uint32_t packed = 0x1234;
    uint8_t hi_byte = 0, lo_byte = 0;
    asm("movb %h2, %0\nmovb %b2, %1" : "=&q"(hi_byte), "=q"(lo_byte) : "a"(packed));

    int mod_val = 10;
    asm("add%z0 $%c1, %0\n{subl $%n2, %k0|sub %k0, %n2}\naddl %3, %0"
        : "+r"(mod_val)
        : "n"(5), "n"(-3), "i"(11));

    // Static inline with `asm inline`, `%=` label, `"i"` constant
    int inl1 = add_imm_inline(100, 7);
    int inl2 = add_imm_inline(200, 13);

    // XMM operands & callee-saved clobbers
    double d = sse_fma_like(3.0, 4.0, 2.5);
    int clob = callee_saved_clobber(19, 23);

    printf("%d %d %d %d %llu:%llu %d %d %d %d %d %02x:%02x %d %d %d %.1f %d\n",
           sum, tied, inout, sh, (unsigned long long)hi, (unsigned long long)lo,
           mem_v, global_x, old_v, ptr_v, cas_ok, hi_byte, lo_byte, mod_val,
           inl1, inl2, d, clob);
    return 0;
}
