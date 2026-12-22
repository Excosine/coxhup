#ifndef COXHUP_FFI_H_
#define COXHUP_FFI_H_

#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct CoxhupSession CoxhupSession;

/*
 * Open a coxhup decoder from data_dir.
 *
 * data_dir must contain base_table.tsv and char_freq.tsv, plus either
 * lexicon.bin (preferred) or word_lexicon.tsv. user_memory.tsv is optional.
 * If user_memory_path is NULL, data_dir/user_memory.tsv is used.
 */
CoxhupSession* coxhup_open(const char* data_dir, const char* user_memory_path);
void coxhup_close(CoxhupSession* session);
int coxhup_forget_candidate(CoxhupSession* session, const char* text);

/*
 * Query candidates.  Returns a newly allocated UTF-8 TSV string with records:
 *
 *   text <TAB> hint <TAB> consumed <TAB> predicted <TAB> segments <TAB> base <LF>
 *
 * caret is a byte offset into input.  Returns NULL on invalid arguments.
 * Free the result with coxhup_free_string().
 */
char* coxhup_query(CoxhupSession* session, const char* input, size_t caret);

/*
 * Record committed selections.  selections_tsv contains one selection per line:
 *
 *   text <TAB> segments <TAB> consumed <TAB> predicted <TAB> rank <TAB> base
 *
 * segments are joined with '|'.  Empty predicted/rank/base fields are optional.
 */
void coxhup_learn_commit(CoxhupSession* session,
                         const char* input,
                         const char* text,
                         const char* selections_tsv);

/*
 * Apply negative feedback to candidates the user skipped before selecting.
 * texts_tsv contains one candidate text per line.
 */
void coxhup_learn_rejection(CoxhupSession* session, const char* texts_tsv);

void coxhup_free_string(char* value);

#ifdef __cplusplus
}
#endif

#endif  // COXHUP_FFI_H_
