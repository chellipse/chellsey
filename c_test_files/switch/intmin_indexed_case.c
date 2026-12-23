/* Regression (fuzz seed 261): this valid, UB-free program made the -O2
   backend panic with "attempt to add with overflow" in select.rs. The
   switch discriminant is a pointer comparison (value 1); the only case
   label is 7, so the case body never executes and its out-of-range index
   through arr2 is not evaluated. The -O2 optimizer nevertheless used the
   stored INT_MIN value of arr1[1] while selecting code for the case body.
   -O0 compiled and ran it correctly. */
int main(void)
{
    _Bool b0 = 0;
    bool *pt2 = &b0;
    signed int arr1[3];
    char arr2[4];
    arr1[1] = -2147483647 - 1;
    switch (pt2 != 0) {
        case 7: {
            arr2[arr1[1]] = 0;
        }
    }
    return 0; /* case 7 not taken */
}
