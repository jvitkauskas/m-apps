/* SPDX-License-Identifier: MPL-2.0
 * Copyright (C) 2026 Charles Vestal */
/* The card's files by path, for the SMB server (smb.rs's Fs): FatFs underneath (fatfs/, ChaN's), one file and one
 * folder kept open between calls so a run of reads, writes or a listing doesn't look its path up each time. Paths are
 * UTF-8, '/' between names, no leading '/', "" the root. Every call returns a FatFs FRESULT (0 done). */
#pragma once
#include <stdint.h>

struct sf_stat {
    uint32_t size;
    uint16_t date, time;                 /* FAT's: the last write */
    uint8_t dir;
};

int sf_mount(void);
void sf_unmount(void);
int sf_stat(const char *path, struct sf_stat *st);
/* entry index of folder path (in the folder's order, without . and ..): its name into name (cap bytes, with its zero)
 * and its facts; 0 there is one, -1 no more, else a FRESULT */
int sf_list(const char *path, uint32_t index, char *name, uint32_t cap, struct sf_stat *st);
int sf_read(const char *path, uint32_t off, void *to, uint32_t n, uint32_t *got);
int sf_write(const char *path, uint32_t off, const void *from, uint32_t n);   /* grows the file; FR_DENIED: the card is full */
int sf_create(const char *path, int dir);            /* FR_EXIST if it's there */
int sf_truncate(const char *path, uint32_t size);    /* cuts, or grows with what was there before */
int sf_remove(const char *path);                     /* a file, or an empty folder (FR_DENIED: not empty) */
int sf_rename(const char *from, const char *to);     /* also into another folder; to must not exist */
int sf_space(uint32_t *total_kb, uint32_t *free_kb);
int sf_flush(void);                                  /* what's written, on the card: the open file's size and FAT */
