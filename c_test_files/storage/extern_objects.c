/* `extern` object declarations (N3220 6.2.2p4): at block scope one names
   the file-scope entity even when a local hides it, or an entity declared
   only later; an unknown-bound array is completed by a later definition;
   a block-scope `extern` of a `static` object keeps internal linkage. */
static int priv = 4;
int shared = 10;
extern int nums[];
int file_shared(void);

int read_later(void) {
    extern int defined_after;
    return defined_after;
}

int main(void) {
    int shared = 1;
    {
        extern int shared;
        shared += 5; /* the file-scope object */
    }
    extern int priv;
    priv *= 2;
    nums[2] = 7;
    return shared + priv + nums[2] + read_later() + file_shared();
    /* 1 + 8 + 7 + 30 + 15 = 61 */
}

int file_shared(void) { return shared; }

int nums[3];
int defined_after = 30;
