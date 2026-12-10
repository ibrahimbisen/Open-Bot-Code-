### Fixed

- Write much less to the disk while an agent streams a reply. Before, OpenBot Code saved the full reply
  about 10 times each second. Now it saves the reply about once each second, and the chat still shows
  the new text at the same speed. The end of the reply, a stop and a quit still save all the text.
