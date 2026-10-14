// Compiled by chellsey; the GCC-built driver owns the buffers and checks ABI boundaries.
long load_sc(signed char *p) { return *p; }
long store_sc(signed char *p, long v) { *p = v; return *p; }
unsigned long load_uc(unsigned char *p) { return *p; }
unsigned long store_uc(unsigned char *p, unsigned long v) { *p = v; return *p; }
long load_ss(short *p) { return *p; }
long store_ss(short *p, long v) { *p = v; return *p; }
unsigned long load_us(unsigned short *p) { return *p; }
unsigned long store_us(unsigned short *p, unsigned long v) { *p = v; return *p; }
long load_si(int *p) { return *p; }
long store_si(int *p, long v) { *p = v; return *p; }
unsigned long load_ui(unsigned int *p) { return *p; }
unsigned long store_ui(unsigned int *p, unsigned long v) { *p = v; return *p; }
long load_sl(long *p) { return *p; }
long store_sl(long *p, long v) { *p = v; return *p; }
unsigned long load_ul(unsigned long *p) { return *p; }
unsigned long store_ul(unsigned long *p, unsigned long v) { *p = v; return *p; }
long load_bool(_Bool *p) { return *p; }
long store_bool(_Bool *p, long v) { *p = v; return *p; }

long update_int(int *p) {
    int i = 0;
    p[i++] += 7;
    long old = p[1]++;
    if (i != 1) return 99;
    return old;
}

int touch_char(signed char *a, unsigned char *b, signed char *c,
               unsigned char *d, signed char *e, unsigned char *f);
int params_char(signed char a, unsigned char b, signed char c,
                unsigned char d, signed char e, unsigned char f) {
    if (a != -1 || b != 200 || c != -3 || d != 201 || e != -5 || f != 202) return 1;
    if (touch_char(&a, &b, &c, &d, &e, &f)) return 2;
    return a != 11 || b != 240 || c != -12 || d != 241 || e != 13 || f != 242;
}

int touch_short(short *a, unsigned short *b, short *c,
                unsigned short *d, short *e, unsigned short *f);
int params_short(short a, unsigned short b, short c,
                 unsigned short d, short e, unsigned short f) {
    if (a != -1 || b != 50000 || c != -3 || d != 50001 || e != -5 || f != 50002) return 1;
    if (touch_short(&a, &b, &c, &d, &e, &f)) return 2;
    return a != 11 || b != 60000 || c != -12 || d != 60001 || e != 13 || f != 60002;
}

int touch_int(int *a, unsigned int *b, int *c,
              unsigned int *d, int *e, unsigned int *f);
int params_int(int a, unsigned int b, int c,
               unsigned int d, int e, unsigned int f) {
    if (a != -1 || b != 3000000000u || c != -3 || d != 3000000001u || e != -5 || f != 3000000002u) return 1;
    if (touch_int(&a, &b, &c, &d, &e, &f)) return 2;
    return a != 11 || b != 4000000000u || c != -12 || d != 4000000001u || e != 13 || f != 4000000002u;
}

int touch_long(long *a, unsigned long *b, long *c,
               unsigned long *d, long *e, unsigned long *f);
int params_long(long a, unsigned long b, long c,
                unsigned long d, long e, unsigned long f) {
    if (a != -1 || b != 0x8000000000000000ul || c != -3 || d != 7 || e != -5 || f != 9) return 1;
    if (touch_long(&a, &b, &c, &d, &e, &f)) return 2;
    return a != 11 || b != 0xfffffffffffffffful || c != -12 || d != 17 || e != 13 || f != 19;
}

int touch_mixed(char *a, short *b, int *c, long *d, _Bool *e, long **f);
int mixed_locals(void) {
    char a = -1;
    short b = -2;
    int c = -3;
    long d = -4;
    _Bool e = 1;
    long *f = &d;
    if (touch_mixed(&a, &b, &c, &d, &e, &f)) return 1;
    return a != 31 || b != 32000 || c != 1234567 || d != -9876543210l || e != 0 || f != &d;
}
