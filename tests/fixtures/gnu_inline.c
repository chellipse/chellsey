#if EXPECT_GNU
#if __GNUC_GNU_INLINE__ != 1 || defined(__GNUC_STDC_INLINE__)
#error wrong GNU inline macros
#endif
#else
#if __GNUC_STDC_INLINE__ != 1 || defined(__GNUC_GNU_INLINE__)
#error wrong ISO inline macros
#endif
#endif

#define GNU __attribute__((gnu_inline))
extern int wrapper(void);
extern inline GNU int wrapper(void) { return 1; }
extern inline GNU int unused(void) { return 2; }
inline GNU int exported(void) { return 3; }
extern inline GNU int promoted(void) { return 4; }
inline GNU int promoted(void);
extern inline GNU int replaced(void) { return 5; }
int replaced(void) { return 6; }
static inline GNU int local(void) { return 7; }
static inline GNU int unused_local(void) { return 8; }

extern inline int with_extern(void) { return 9; }
inline int without_extern(void) { return 10; }
int call(void) { return wrapper() + local() + replaced() + with_extern() + without_extern(); }
