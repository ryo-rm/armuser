/* The version of these headers. ARMU_VERSION holds the three numbers in one word, as the macro below
   writes it; armu_version() of cpu.h returns that of the library a program runs with. From 1.0.0 on, a release of the same major version may add to the headers
   and removes or changes nothing: a program built with these headers runs with a library of this version or of a later one of the same major version. */
#ifndef ARMUSER_VERSION_H
#define ARMUSER_VERSION_H
#define ARMU_VERSION_MAJOR 1
#define ARMU_VERSION_MINOR 0
#define ARMU_VERSION_PATCH 1
#define ARMU_VERSION ((ARMU_VERSION_MAJOR << 16) | (ARMU_VERSION_MINOR << 8) | ARMU_VERSION_PATCH)
#endif
