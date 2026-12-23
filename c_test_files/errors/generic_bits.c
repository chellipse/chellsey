// error: has signed type
int f(void) { return __builtin_clzg(1); }
// ---
// error: has unsigned type
int f(void) { return __builtin_ffsg(1U); }
// ---
// error: has boolean type
int f(void) { return __builtin_stdc_count_zeros((_Bool)1); }
// ---
// error: argument 2
int f(void) { return __builtin_ctzg(0U, 1.0); }
// ---
// error: has enumerated type
enum E { A };
int f(enum E e) { return __builtin_stdc_bit_width(e); }
