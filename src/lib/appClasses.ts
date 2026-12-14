/**
 * Voice chats and browsers, matched by exe: the usual sources of sudden loud sounds
 * (soundboards, join sounds, autoplay videos). browser.exe is Yandex Browser.
 */
export const CHAT_OR_BROWSER_EXE =
  /^(discord|telegram|ts3client_win64|teamspeak|skype|zoom|ms-teams|teams|chrome|firefox|msedge|opera|brave|vivaldi|browser)(\.exe)?$/i;

/** Start level for apps that appear while FlowMix runs (Ear Guard default). */
export const EAR_GUARD_CEILING = 0.65;
