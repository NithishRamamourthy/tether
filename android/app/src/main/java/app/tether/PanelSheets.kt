package app.tether

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.pager.PagerState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch

/** What has to be filled in for a widget or a page. */
@Composable
fun PanelSheets(pager: PagerState) {
    val sheet = PanelModel.sheet ?: return
    // The bars of Android are the way out of the keyboard that everybody knows.
    DisposableEffect(Unit) {
        Model.typing = true
        onDispose { Model.typing = false }
    }
    val close = { PanelModel.sheet = null }
    when (sheet) {
        Sheet.City -> CitySheet(close)
        Sheet.NewTimer -> TimerSheet(close)
        is Sheet.Note -> NoteSheet(sheet.widget, close)
        is Sheet.OnePage -> PagesSheet(sheet.page, pager, close)
    }
}

private val words = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences, imeAction = ImeAction.Done)

@Composable
private fun CitySheet(close: () -> Unit) = Page("Weather", close) {
    var name by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var found by remember { mutableStateOf<List<City>?>(null) }
    var failed by remember { mutableStateOf(false) }
    val keyboard = LocalSoftwareKeyboardController.current
    val go = {
        if (name.isNotBlank() && !busy) {
            // It would cover what is found.
            keyboard?.hide()
            busy = true
            Weather.find(name.trim()) {
                busy = false
                found = it
                failed = it == null
            }
        }
    }
    Words("Type a city. Tether does not ask where you are.", Modifier.padding(bottom = 12.dp), color = Look.quiet)
    Field(name, "City", options = words.copy(imeAction = ImeAction.Search), done = go) {
        name = it.take(60)
        found = null
        failed = false
    }
    Raised(if (busy) "Searching" else "Search", Modifier.fillMaxWidth().padding(top = 14.dp), main = found.isNullOrEmpty(), enabled = name.isNotBlank() && !busy, onClick = go)
    if (failed) Words("Open-Meteo cannot be reached. Is this phone online?", Modifier.padding(top = 14.dp), color = Look.accent)
    if (found?.isEmpty() == true) Words("There is no such city.", Modifier.padding(top = 14.dp), color = Look.accent)
    for (city in found ?: emptyList()) {
        val text = if (city.region.isEmpty()) city.name else "${city.name}, ${city.region}"
        Raised(text, Modifier.fillMaxWidth().padding(top = 14.dp)) {
            Weather.choose(city)
            close()
        }
    }
    Words("Weather data by Open-Meteo.com, CC BY 4.0.", Modifier.padding(top = 24.dp, bottom = 24.dp), size = 14.sp, color = Look.quiet)
}

@Composable
private fun TimerSheet(close: () -> Unit) = Page("New timer", close) {
    var name by remember { mutableStateOf("") }
    var minutes by remember { mutableStateOf("") }
    val start = startTimer()
    val time = minutes.toIntOrNull()?.takeIf { it in 1..Timers.LONGEST }
    val go = {
        if (time != null) {
            start(name.trim(), time)
            close()
        }
    }
    val number = KeyboardOptions(keyboardType = KeyboardType.Number, imeAction = ImeAction.Done)
    Field(minutes, "Minutes", options = number, done = go) { minutes = it.filter(Char::isDigit).take(4) }
    Field(name, "Name, such as Tea", Modifier.padding(top = 14.dp), words, go) { name = it.take(30) }
    if (minutes.isNotEmpty() && time == null) Words("From 1 minute to 24 hours, which is 1440 minutes.", Modifier.padding(top = 14.dp), color = Look.accent)
    Raised("Start", Modifier.fillMaxWidth().padding(top = 18.dp, bottom = 24.dp), main = true, enabled = time != null, onClick = go)
}

@Composable
private fun NoteSheet(id: String, close: () -> Unit) = Page("Note", close) {
    val page = PanelModel.layout.pages.find { page -> page.widgets.any { it.id == id } }
    val text = page?.widgets?.find { it.id == id }?.text ?: ""
    val field = remember { FocusRequester() }
    LaunchedEffect(Unit) { field.requestFocus() }
    BasicTextField(
        text,
        { new ->
            // Kept with every letter, so nothing is lost however the user leaves.
            if (page != null) {
                PanelModel.change(
                    PanelModel.layout.change(page.id) { now ->
                        now.copy(widgets = now.widgets.map { if (it.id == id) it.copy(text = new.take(Arrange.LONGEST_NOTE)) else it })
                    },
                )
            }
        },
        Modifier
            .fillMaxWidth()
            .focusRequester(field)
            .background(Look.deep, Look.corner)
            .border(1.dp, Color(0xff8d5f7c), Look.corner)
            .heightIn(min = 110.dp)
            .padding(18.dp, 16.dp)
            .semantics { contentDescription = "Note" },
        textStyle = TextStyle(Look.text, 17.sp, fontFamily = Look.plain, lineHeight = 1.4.em),
        cursorBrush = SolidColor(Look.accent),
        keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
    )
    Raised("Done", Modifier.fillMaxWidth().padding(top = 16.dp, bottom = 24.dp), main = true, onClick = close)
}

/** The name and the order of the pages. */
@Composable
private fun PagesSheet(id: String, pager: PagerState, close: () -> Unit) = Page("Pages", close) {
    val scope = rememberCoroutineScope()
    val layout = PanelModel.layout
    val index = layout.pages.indexOfFirst { it.id == id }
    val page = layout.pages.getOrNull(index) ?: return@Page
    var name by remember(id) { mutableStateOf(page.name) }
    var sure by remember(id) { mutableStateOf("") }
    fun show(at: Int) = scope.launch {
        // The pager has to know of the page first.
        snapshotFlow { pager.pageCount }.first { it > at }
        pager.scrollToPage(at)
    }
    fun swap(with: Int) {
        val pages = layout.pages.toMutableList()
        pages[index] = pages[with].also { pages[with] = page }
        PanelModel.change(Layout(pages))
        show(with)
    }
    Words("Name of this page", Modifier.padding(bottom = 8.dp), weight = 600)
    Field(name, "Name", options = words, done = close) { new ->
        name = new.take(Arrange.LONGEST_NAME)
        val clean = Arrange.name(name)
        if (clean.isNotEmpty()) PanelModel.change(PanelModel.layout.change(id) { it.copy(name = clean) })
    }
    Row(Modifier.padding(top = 16.dp), Arrangement.spacedBy(14.dp)) {
        Raised("Further left", Modifier.weight(1f), enabled = index > 0) { swap(index - 1) }
        Raised("Further right", Modifier.weight(1f), enabled = index < layout.pages.lastIndex) { swap(index + 1) }
    }
    Raised(if (sure == "remove") "Really remove ${page.name}" else "Remove this page", Modifier.fillMaxWidth().padding(top = 16.dp), enabled = layout.pages.size > 1) {
        if (sure == "remove") {
            PanelModel.change(Layout(layout.pages - page))
            close()
        } else {
            sure = "remove"
        }
    }
    Words("All pages", Modifier.padding(top = 28.dp, bottom = 10.dp), weight = 600)
    Raised("Add an empty page", Modifier.fillMaxWidth(), enabled = layout.pages.size < Arrange.MOST_PAGES) {
        val new = PanelPage(layout.newId(), "New", emptyList())
        PanelModel.change(Layout(layout.pages + new))
        PanelModel.sheet = Sheet.OnePage(new.id)
        show(layout.pages.size)
    }
    Raised(if (sure == "reset") "Really lose my pages and notes" else "Back to the first pages", Modifier.fillMaxWidth().padding(top = 16.dp, bottom = 24.dp)) {
        if (sure == "reset") {
            PanelModel.change(Arrange.usual())
            close()
            show(0)
        } else {
            sure = "reset"
        }
    }
}
