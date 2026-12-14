/* Address constants as static initializers (N3220 6.6p9): the address of
   a static object, plus or minus an integer constant, through `&a[i]`,
   array decay, `&*`, casts between pointer types, `?:` on constants, and
   null pointers — in file-scope and block-scope statics alike, including
   the address of an object defined further down. */
int g = 3;
int arr[5];
extern long defined_later_storage[];
int *pg = &g;
int *past = &g + 1;
int *third = &arr[2];
int *decayed = arr;
int *back = arr + 4 - 1;
int *same = &*&arr[1];
int **pp = &pg;
int (*whole)[5] = &arr;
char *bytes = (char *)&arr[1] + 2;
void *opaque = &g;
int *none = 0;
int *also_none = (void *)0;
int *picked = sizeof(int) == 4 ? &arr[4] : &g;
long *forward = &defined_later_storage[1];
/* GNU C folds the distance between addresses in one object */
long span = &arr[4] - &arr[1];
/* and an address cast to a 64-bit integer */
unsigned long as_int = (unsigned long)&arr[2];

int main(void) {
    static int *local = &arr[3];
    static int **local_pp = &local;
    for (int i = 0; i < 5; i++)
        arr[i] = i * 10;
    if (*pg != 3 || past != pg + 1 || *third != 20 || *decayed != 0 || *back != 30)
        return 1;
    if (*same != 10 || **pp != 3 || (*whole)[4] != 40 || *(int *)opaque != 3)
        return 2;
    if (none || also_none || *picked != 40 || **local_pp != 30)
        return 3;
    if (bytes != (char *)arr + 6 || forward != &defined_later_storage[1] || span != 3 ||
        (int *)as_int != third)
        return 4;
    return 0;
}

long defined_later_storage[3];
