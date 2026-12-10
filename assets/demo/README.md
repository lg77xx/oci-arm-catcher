# Demo assets — inherited from upstream, to be replaced or dropped

`assets/demo.gif` and `assets/discover.gif` were recorded by the upstream project
([deeplabua/oci-arm-catcher](https://github.com/deeplabua/oci-arm-catcher)) and came with the
fork. They are **kept for now** but are not this fork's own material:

- they demo the A1.Flex hunt only — no `SHAPE=VM.Standard.E2.1.Micro`, no `COUNT=2`,
  no webhook notification;
- the VHS theme in the `.tape` files is named `deeplab` (internal label only, not visible
  in the GIFs).

Decision pending: either **re-record** them (`vhs assets/demo/demo.tape` against the local
mock, `assets/demo/mock-oci.py`, with `OCI_FREE_CATCHER_ENDPOINT=http://127.0.0.1:8799`) so
they show this fork's features, or **drop** them and the README lines that embed them.

Until then, do not treat the GIFs as documentation of current behaviour.
