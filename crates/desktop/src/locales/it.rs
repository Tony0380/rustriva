use crate::Command::{self, *};
use crate::settings::Problem;

pub(super) fn message(problem: Problem) -> String {
    match problem {
        Problem::Invalid => "Impostazione o azione non disponibile.",
        Problem::Managed => "Questa impostazione è gestita dalla tua organizzazione.",
        Problem::Stale => "La selezione è cambiata. Controllala e riprova.",
        Problem::SaveFailed => "Impossibile salvare l’impostazione.",
        Problem::ApplyFailed => "Impossibile applicare l’impostazione.",
        Problem::DuplicateLanguages(1) => "Rimuovi una lingua duplicata.",
        Problem::DuplicateLanguages(n) => return format!("Rimuovi {n} lingue duplicate."),
    }
    .into()
}

pub(super) const NAMES: &[(Command, &str)] = &[
    (FocusAddressBar, "Attiva la barra degli indirizzi"),
    (SubmitAddress, "Vai all'indirizzo"),
    (Back, "Torna indietro"),
    (Forward, "Vai avanti"),
    (Reload, "Ricarica la pagina"),
    (FindInPage, "Trova nella pagina"),
    (OpenFavorites, "Apri preferiti"),
    (MoveWorkspace, "Sposta area di lavoro in un’altra finestra"),
    (ReopenWindow, "Riapri finestra"),
    (AddFavorite, "Aggiungi ai preferiti"),
    (OpenDownloads, "Apri i download"),
    (NewPrivateWindow, "Apri una finestra privata"),
    (NewTab, "Apri una nuova scheda"),
    (CloseTab, "Chiudi scheda"),
    (ReopenClosedTab, "Riapri la scheda chiusa"),
    (NextTab, "Passa alla scheda successiva"),
    (PreviousTab, "Passa alla scheda precedente"),
    (SelectTab, "Seleziona scheda"),
    (PinTab, "Fissa scheda"),
    (UnpinTab, "Rimuovi la scheda da quelle fissate"),
    (CollapseGroup, "Comprimi il gruppo di schede"),
    (ExpandGroup, "Espandi il gruppo di schede"),
    (OpenWorkspaceMenu, "Apri il menu delle aree di lavoro"),
    (CreateBlankWorkspace, "Crea un'area di lavoro vuota"),
    (
        CreateWorkspaceFromWindow,
        "Crea un'area di lavoro da questa finestra",
    ),
    (OpenWorkspace, "Apri area di lavoro"),
    (
        OpenWorkspaceInNewWindow,
        "Apri l'area di lavoro in una nuova finestra",
    ),
    (ReturnToDefault, "Torna all'area di lavoro predefinita"),
    (EditWorkspace, "Modifica area di lavoro"),
    (CloseWorkspace, "Chiudi area di lavoro"),
    (RequestWorkspaceDeletion, "Elimina area di lavoro…"),
];
