// std: gnu17
#define _GNU_SOURCE
#include <pthread.h>

int main(void) {
    pthread_mutexattr_t attr;
    int robust = -1;
    int robust_np = -1;
    if (pthread_mutexattr_init(&attr) != 0) return 1;
    int failed = pthread_mutexattr_setrobust(&attr, PTHREAD_MUTEX_ROBUST) != 0
        || pthread_mutexattr_getrobust(&attr, &robust) != 0
        || pthread_mutexattr_getrobust_np(&attr, &robust_np) != 0
        || robust != PTHREAD_MUTEX_ROBUST || robust_np != robust;
    return pthread_mutexattr_destroy(&attr) != 0 || failed;
}
