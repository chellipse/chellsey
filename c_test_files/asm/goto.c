#include <stdio.h>

static int classify(int x) {
    asm goto(
        "testl %0, %0\n"
        "jz %l[zero]\n"
        "js %l[neg]\n"
        :
        : "r"(x)
        : "cc"
        : zero, neg);
    return 1;
zero:
    return 0;
neg:
    return -1;
}

static int add_check_overflow(int a, int b, int *res) {
    int out = a;
    asm goto(
        "addl %1, %0\n"
        "jo %l[ovf]\n"
        : "+r"(out)
        : "r"(b)
        : "cc"
        : ovf);
    *res = out;
    return 0;
ovf:
    *res = out;
    return 1;
}

static int numbered_with_inout(int x) {
    int v = x;
    // operand 0 is `+r`(v), implicit input 1 is matching input, label 0 is `%l2`
    asm goto(
        "addl $10, %0\n"
        "cmpl $20, %0\n"
        "jg %l2\n"
        : "+r"(v)
        :
        : "cc"
        : big);
    return v;
big:
    return v + 1000;
}

static inline __attribute__((always_inline)) int inline_goto_helper(int x) {
    asm inline goto(
        "cmpl $0, %0\n"
        "je .Ldone%=\n"
        "jmp %l[nonzero]\n"
        ".Ldone%=:\n"
        :
        : "r"(x)
        : "cc"
        : nonzero);
    return 11;
nonzero:
    return 22;
}

static int loop_asm_goto(int n) {
    int sum = 0;
    for (int i = 0; i < n; i++) {
        asm goto(
            "cmpl $3, %0\n"
            "je %l[skip]\n"
            :
            : "r"(i)
            : "cc"
            : skip);
        sum += i * 10;
    skip:
        sum += 1;
    }
    return sum;
}

static int local_label_goto(int x) {
    int r = ({
        __label__ hit;
        int out = 5;
        asm goto("testl %0, %0\njnz %l[hit]\n" :: "r"(x) : "cc" : hit);
        out = 7;
        goto done;
    hit:
        out = 99;
    done:
        out;
    });
    return r;
}

static int cleanup_log = 0;
static void mark_cleanup(int *p) { cleanup_log += *p; }

static int cleanup_on_goto(int take) {
    {
        int tag __attribute__((cleanup(mark_cleanup))) = 42;
        asm goto("testl %0, %0\njnz %l[out]\n" :: "r"(take) : "cc" : out);
        tag = 10;
    }
    return 1;
out:
    return 2;
}

int main(void) {
    int r1 = 0, r2 = 0;
    int ov1 = add_check_overflow(10, 25, &r1);
    int ov2 = add_check_overflow(2000000000, 2000000000, &r2);
    int c1 = cleanup_on_goto(0);
    int log1 = cleanup_log;
    int c2 = cleanup_on_goto(1);
    int log2 = cleanup_log;

    printf("%d %d %d | %d:%d %d:%d | %d %d | %d %d | %d | %d %d | %d:%d %d:%d\n",
           classify(-5), classify(0), classify(9),
           ov1, r1, ov2, r2,
           numbered_with_inout(5), numbered_with_inout(15),
           inline_goto_helper(0), inline_goto_helper(3),
           loop_asm_goto(6),
           local_label_goto(0), local_label_goto(1),
           c1, log1, c2, log2);
    return 0;
}
