/* SPDX-License-Identifier: MPL-2.0
 * Copyright (C) 2026 Charles Vestal */
/* share_fs.h says what this is. */
#include "share_fs.h"
#include "fatfs/ff.h"

static FATFS fs;
static FIL file;                        /* the file kept open (file_path), read and write */
static char file_path[300];
static uint8_t file_open, file_dirty;
static DIR dir;                         /* the folder being listed (dir_path), its next entry dir_next */
static char dir_path[300];
static uint8_t dir_open;
static uint32_t dir_next;

static void copy(char *to, const char *from, uint32_t cap)
{
    uint32_t i;
    for (i = 0; i + 1u < cap && from[i]; i++)
        to[i] = from[i];
    to[i] = 0;
}
static int same(const char *a, const char *b)
{
    while (*a && *a == *b)
        a++, b++;
    return *a == *b;
}

static int file_close(void)
{
    FRESULT r = FR_OK;
    if (file_open)
        r = f_close(&file);
    file_open = file_dirty = 0;
    return r;
}
static void dir_close(void)
{
    if (dir_open)
        f_closedir(&dir);
    dir_open = 0;
}
static void forget(void)                /* before anything that changes a folder: nothing kept open */
{
    file_close();
    dir_close();
}

static int file_at(const char *path)    /* path's file open as `file` */
{
    FRESULT r;
    if (file_open && same(file_path, path))
        return FR_OK;
    file_close();
    r = f_open(&file, path, FA_READ | FA_WRITE | FA_OPEN_EXISTING);
    if (r == FR_DENIED)                 /* read-only */
        r = f_open(&file, path, FA_READ | FA_OPEN_EXISTING);
    if (r == FR_OK) {
        copy(file_path, path, sizeof file_path);
        file_open = 1;
    }
    return r;
}

int sf_mount(void)
{
    file_open = dir_open = 0;
    return f_mount(&fs, "", 1);
}
void sf_unmount(void)
{
    forget();
    f_mount(0, "", 0);
}

int sf_stat(const char *path, struct sf_stat *st)
{
    FILINFO fi;
    FRESULT r;
    if (!path[0]) {
        st->size = 0;
        st->date = st->time = 0;
        st->dir = 1;
        return FR_OK;
    }
    if (file_open && file_dirty && same(file_path, path))
        f_sync(&file);                  /* (its size as written) */
    r = f_stat(path, &fi);
    if (r != FR_OK)
        return r;
    st->size = (uint32_t)fi.fsize;
    st->date = fi.fdate;
    st->time = fi.ftime;
    st->dir = (fi.fattrib & AM_DIR) != 0;
    return FR_OK;
}

int sf_list(const char *path, uint32_t index, char *name, uint32_t cap, struct sf_stat *st)
{
    FILINFO fi;
    FRESULT r;
    if (!dir_open || !same(dir_path, path) || dir_next > index) {
        dir_close();
        r = f_opendir(&dir, path);
        if (r != FR_OK)
            return r;
        copy(dir_path, path, sizeof dir_path);
        dir_open = 1;
        dir_next = 0;
    }
    for (;;) {
        r = f_readdir(&dir, &fi);
        if (r != FR_OK) {
            dir_close();
            return r;
        }
        if (!fi.fname[0]) {
            dir_next = 0xFFFFFFFFu;     /* (the end: open again for any index) */
            return -1;
        }
        if (dir_next++ == index)
            break;
    }
    copy(name, fi.fname, cap);
    st->size = (uint32_t)fi.fsize;
    st->date = fi.fdate;
    st->time = fi.ftime;
    st->dir = (fi.fattrib & AM_DIR) != 0;
    return 0;
}

int sf_read(const char *path, uint32_t off, void *to, uint32_t n, uint32_t *got)
{
    UINT br = 0;
    FRESULT r = file_at(path);
    *got = 0;
    if (r != FR_OK)
        return r;
    if (off >= f_size(&file))
        return FR_OK;
    r = f_lseek(&file, off);
    if (r == FR_OK)
        r = f_read(&file, to, n, &br);
    *got = br;
    return r;
}

int sf_write(const char *path, uint32_t off, const void *from, uint32_t n)
{
    UINT bw = 0;
    FRESULT r = file_at(path);
    if (r != FR_OK)
        return r;
    r = f_lseek(&file, off);            /* (past the end, in write mode: the file grows to it) */
    if (r == FR_OK && f_tell(&file) != off)
        return FR_DENIED;               /* (no room to grow to it) */
    if (r == FR_OK)
        r = f_write(&file, from, n, &bw);
    file_dirty = 1;
    if (r == FR_OK && bw != n)
        return FR_DENIED;               /* the card is full */
    return r;
}

int sf_create(const char *path, int is_dir)
{
    FRESULT r;
    forget();
    if (is_dir)
        return f_mkdir(path);
    r = f_open(&file, path, FA_WRITE | FA_CREATE_NEW);
    if (r == FR_OK)
        r = f_close(&file);
    return r;
}

int sf_truncate(const char *path, uint32_t size)
{
    FRESULT r = file_at(path);
    if (r != FR_OK)
        return r;
    r = f_lseek(&file, size);
    if (r == FR_OK && f_tell(&file) != size)
        return FR_DENIED;
    if (r == FR_OK)
        r = f_truncate(&file);
    if (r == FR_OK)
        r = f_sync(&file);
    file_dirty = 0;
    return r;
}

int sf_remove(const char *path)
{
    forget();
    return f_unlink(path);
}

int sf_rename(const char *from, const char *to)
{
    forget();
    return f_rename(from, to);
}

int sf_space(uint32_t *total_kb, uint32_t *free_kb)
{
    FATFS *f;
    DWORD clusters;
    FRESULT r = f_getfree("", &clusters, &f);
    if (r != FR_OK)
        return r;
    *total_kb = (uint32_t)(f->n_fatent - 2u) * f->csize / 2u;
    *free_kb = (uint32_t)clusters * f->csize / 2u;
    return FR_OK;
}

int sf_flush(void)
{
    FRESULT r = FR_OK;
    if (file_open && file_dirty)
        r = f_sync(&file);
    file_dirty = 0;
    return r;
}
